//! Removable-volume monitoring through UDisks2 on the system D-Bus.

use super::model::VolumeEvent;
use super::monitor::RemovableMediaMonitor;
use super::mounted::{MountedVolumes, ObservedVolume};
use futures::StreamExt;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;
use tokio::sync::mpsc::Sender;
use zbus::message::Type;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue};
use zbus::{Connection, MatchRule, Message, MessageStream};

const UDISKS_SERVICE: &str = "org.freedesktop.UDisks2";
const UDISKS_ROOT: &str = "/org/freedesktop/UDisks2";
const BLOCK_INTERFACE: &str = "org.freedesktop.UDisks2.Block";
const DRIVE_INTERFACE: &str = "org.freedesktop.UDisks2.Drive";
const FILESYSTEM_INTERFACE: &str = "org.freedesktop.UDisks2.Filesystem";
const OBJECT_MANAGER_INTERFACE: &str = "org.freedesktop.DBus.ObjectManager";
const PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
const DBUS_SERVICE: &str = "org.freedesktop.DBus";

/// Mount points that belong to the running system. UDisks2 does not hint at them on a drive that can
/// be unplugged.
const SYSTEM_MOUNT_PATHS: &[&str] = &[
    "/",
    "/boot",
    "/boot/efi",
    "/boot/firmware",
    "/efi",
    "/home",
    "/opt",
    "/root",
    "/srv",
    "/tmp",
    "/usr",
    "/var",
    "/var/log",
];

/// How long application startup waits for UDisks2, which D-Bus may have to start first.
const STARTUP_TIMEOUT: Duration = Duration::from_secs(3);

type Properties = HashMap<String, OwnedValue>;
type Interfaces = HashMap<String, Properties>;
type ManagedObjects = HashMap<OwnedObjectPath, Interfaces>;

#[derive(Default)]
pub struct LinuxRemovableMediaMonitor;

impl RemovableMediaMonitor for LinuxRemovableMediaMonitor {
    fn start(&self, tx: Sender<VolumeEvent>) -> Result<(), String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("lymic-device-monitor".to_string())
            .spawn(move || {
                zbus::block_on(async move {
                    let monitor = match UDisksMonitor::connect().await {
                        Ok(monitor) => monitor,
                        Err(error) => {
                            let error = format!("UDisks2 is not available: {error}");
                            if ready_tx.send(Err(error.clone())).is_err() {
                                eprintln!("Failed to start removable volume monitor: {error}");
                            }
                            return;
                        }
                    };
                    let _ = ready_tx.send(Ok(()));
                    monitor.run(tx).await;
                });
            })
            .map_err(|error| error.to_string())?;

        match ready_rx.recv_timeout(STARTUP_TIMEOUT) {
            Ok(result) => result,
            // The thread keeps waiting for UDisks2 and seeds mounted volumes once it answers.
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => Ok(()),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Err("UDisks2 monitor stopped during startup".to_string())
            }
        }
    }
}

struct UDisksMonitor {
    /// Reads snapshots. A connection stops receiving, replies included, while one of its signal
    /// queues is full, so a burst of signals must not share it with a pending method call.
    queries: Connection,
    changes: MessageStream,
    owner_changes: MessageStream,
    objects: UDisksObjects,
}

impl UDisksMonitor {
    async fn connect() -> zbus::Result<Self> {
        let queries = Connection::system().await?;
        let signals = Connection::system().await?;

        // Subscribe before taking the snapshot so that no change falls between the two. Signals
        // that the snapshot already includes are replayed in order and end in the same state.
        // The busy subscription comes last because subscribing awaits replies on this connection.
        let owner_changes = MessageStream::for_match_rule(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(DBUS_SERVICE)?
                .interface(DBUS_SERVICE)?
                .member("NameOwnerChanged")?
                .arg(0, UDISKS_SERVICE)?
                .build(),
            &signals,
            None,
        )
        .await?;
        let changes = MessageStream::for_match_rule(
            MatchRule::builder()
                .msg_type(Type::Signal)
                .sender(UDISKS_SERVICE)?
                .path_namespace(UDISKS_ROOT)?
                .build(),
            &signals,
            None,
        )
        .await?;

        let objects = fetch_objects(&queries).await?;
        Ok(Self {
            queries,
            changes,
            owner_changes,
            objects,
        })
    }

    async fn run(self, tx: Sender<VolumeEvent>) {
        let Self {
            queries,
            changes,
            owner_changes,
            mut objects,
        } = self;
        let mut signals = futures::stream::select(changes, owner_changes);
        let mut volumes = MountedVolumes::default();

        loop {
            let observed = objects.observed_volumes(&MountRoots::read());
            for event in volumes.reconcile(&observed) {
                if tx.send(event).await.is_err() {
                    return;
                }
            }

            let message = match signals.next().await {
                Some(Ok(message)) => message,
                Some(Err(error)) => {
                    eprintln!("Removable volume monitor lost the system D-Bus: {error}");
                    return;
                }
                None => return,
            };
            match objects.apply(&message) {
                Ok(Applied::Updated) => {}
                Ok(Applied::SnapshotRequired) => match fetch_objects(&queries).await {
                    Ok(snapshot) => objects = snapshot,
                    Err(error) => eprintln!("Could not read UDisks2 volumes: {error}"),
                },
                Err(error) => eprintln!("Ignoring an unreadable UDisks2 signal: {error}"),
            }
        }
    }
}

async fn fetch_objects(connection: &Connection) -> zbus::Result<UDisksObjects> {
    let reply = connection
        .call_method(
            Some(UDISKS_SERVICE),
            UDISKS_ROOT,
            Some(OBJECT_MANAGER_INTERFACE),
            "GetManagedObjects",
            &(),
        )
        .await?;
    Ok(UDisksObjects::from_snapshot(reply.body().deserialize()?))
}

#[derive(Debug, PartialEq, Eq)]
enum Applied {
    Updated,
    /// The signal does not carry the new state, so it has to be read again.
    SnapshotRequired,
}

/// The properties of UDisks2 objects that identify mounted removable volumes.
#[derive(Debug, Default)]
struct UDisksObjects(BTreeMap<String, UDisksObject>);

#[derive(Debug, Default)]
struct UDisksObject {
    block: BlockDevice,
    mount_paths: Vec<String>,
    drive_removable: bool,
}

#[derive(Debug, Default)]
struct BlockDevice {
    uuid: Option<String>,
    label: Option<String>,
    filesystem: Option<String>,
    drive: Option<String>,
    crypto_backing_device: Option<String>,
}

impl UDisksObjects {
    fn from_snapshot(snapshot: ManagedObjects) -> Self {
        let mut objects = Self::default();
        for (path, interfaces) in snapshot {
            objects.add_interfaces(path.as_str(), &interfaces);
        }
        objects
    }

    fn apply(&mut self, message: &Message) -> zbus::Result<Applied> {
        let header = message.header();
        let interface = header.interface().map(|name| name.as_str());
        let member = header.member().map(|name| name.as_str());
        let body = message.body();

        match (interface, member) {
            (Some(OBJECT_MANAGER_INTERFACE), Some("InterfacesAdded")) => {
                let (path, interfaces): (OwnedObjectPath, Interfaces) = body.deserialize()?;
                self.add_interfaces(path.as_str(), &interfaces);
            }
            (Some(OBJECT_MANAGER_INTERFACE), Some("InterfacesRemoved")) => {
                let (path, interfaces): (OwnedObjectPath, Vec<String>) = body.deserialize()?;
                self.remove_interfaces(path.as_str(), &interfaces);
            }
            (Some(PROPERTIES_INTERFACE), Some("PropertiesChanged")) => {
                let (interface, changed, invalidated): (String, Properties, Vec<String>) =
                    body.deserialize()?;
                if let Some(path) = header.path() {
                    self.update_properties(path.as_str(), &interface, &changed);
                }
                if is_tracked(&interface) && !invalidated.is_empty() {
                    return Ok(Applied::SnapshotRequired);
                }
            }
            (Some(DBUS_SERVICE), Some("NameOwnerChanged")) => {
                let (_, _, new_owner): (String, String, String) = body.deserialize()?;
                // Volumes stay mounted while UDisks2 restarts, so only a new owner is re-read.
                if !new_owner.is_empty() {
                    return Ok(Applied::SnapshotRequired);
                }
            }
            _ => {}
        }
        Ok(Applied::Updated)
    }

    fn add_interfaces(&mut self, path: &str, interfaces: &Interfaces) {
        for (interface, properties) in interfaces {
            self.update_properties(path, interface, properties);
        }
    }

    fn update_properties(&mut self, path: &str, interface: &str, properties: &Properties) {
        if !is_tracked(interface) {
            return;
        }
        let object = self.0.entry(path.to_string()).or_default();
        for (name, value) in properties {
            match (interface, name.as_str()) {
                (BLOCK_INTERFACE, "IdUUID") => object.block.uuid = string(value),
                (BLOCK_INTERFACE, "IdLabel") => object.block.label = string(value),
                (BLOCK_INTERFACE, "IdType") => object.block.filesystem = string(value),
                (BLOCK_INTERFACE, "Drive") => object.block.drive = object_path(value),
                (BLOCK_INTERFACE, "CryptoBackingDevice") => {
                    object.block.crypto_backing_device = object_path(value);
                }
                (FILESYSTEM_INTERFACE, "MountPoints") => object.mount_paths = mount_paths(value),
                // Covers removable media as well as hotpluggable drives such as USB disks.
                (DRIVE_INTERFACE, "Removable") => {
                    object.drive_removable = bool::try_from(value).unwrap_or(false);
                }
                _ => {}
            }
        }
    }

    fn remove_interfaces(&mut self, path: &str, interfaces: &[String]) {
        let Some(object) = self.0.get_mut(path) else {
            return;
        };
        for interface in interfaces {
            match interface.as_str() {
                BLOCK_INTERFACE => object.block = BlockDevice::default(),
                FILESYSTEM_INTERFACE => object.mount_paths.clear(),
                DRIVE_INTERFACE => object.drive_removable = false,
                _ => {}
            }
        }
    }

    fn observed_volumes(&self, roots: &MountRoots) -> BTreeMap<String, ObservedVolume> {
        // A system that boots from a card or USB drive keeps all of that drive's volumes.
        let system_drives: BTreeSet<&str> = self
            .0
            .values()
            .filter(|object| object.is_system())
            .flat_map(|object| self.drives(&object.block))
            .collect();

        let mut observed: BTreeMap<String, ObservedVolume> = BTreeMap::new();
        for (path, object) in &self.0 {
            let drives = self.drives(&object.block);
            let removable = !object.is_system()
                && drives.iter().any(|drive| {
                    !system_drives.contains(drive)
                        && self
                            .0
                            .get(*drive)
                            .is_some_and(|drive| drive.drive_removable)
                });
            if !removable {
                continue;
            }
            for mount_path in &object.mount_paths {
                let Some(volume_id) = object.block.volume_id(roots.get(mount_path)) else {
                    continue;
                };
                observed
                    .entry(format!("{path} {volume_id}"))
                    .or_insert_with(|| ObservedVolume {
                        removable,
                        volume_id: Some(volume_id),
                        label: object.block.label.clone(),
                        mount_paths: Vec::new(),
                    })
                    .mount_paths
                    .push(mount_path.clone());
            }
        }
        observed
    }

    /// The drive of a block device. An unlocked encrypted volume has none of its own, only the
    /// device that backs it.
    fn drives<'a>(&'a self, block: &'a BlockDevice) -> Vec<&'a str> {
        let backing_block = block
            .crypto_backing_device
            .as_ref()
            .and_then(|path| self.0.get(path))
            .map(|object| &object.block);
        [Some(block), backing_block]
            .into_iter()
            .flatten()
            .filter_map(|block| block.drive.as_deref())
            .collect()
    }
}

impl UDisksObject {
    fn is_system(&self) -> bool {
        self.mount_paths
            .iter()
            .any(|path| SYSTEM_MOUNT_PATHS.contains(&path.as_str()))
    }
}

impl BlockDevice {
    /// Identifies what one mount of this device shows, given the directory of the filesystem it
    /// exposes. UDisks2 lists every mount of a device, although they can show different content.
    fn volume_id(&self, mount_root: Option<&str>) -> Option<String> {
        let uuid = self.uuid.as_deref().filter(|uuid| !uuid.is_empty())?;
        let is_btrfs = self.filesystem.as_deref() == Some("btrfs");
        match mount_root {
            Some("/") => Some(uuid.to_string()),
            // Subvolumes share the UUID of their filesystem.
            Some(subvolume) if is_btrfs => Some(format!("{uuid}:{subvolume}")),
            // A bind mount of a single directory.
            Some(_) => None,
            None => (!is_btrfs).then(|| uuid.to_string()),
        }
    }
}

/// The directory of its filesystem that each mount exposes, by mount path.
#[derive(Debug, Default)]
struct MountRoots(HashMap<String, String>);

impl MountRoots {
    fn read() -> Self {
        // Without it, only btrfs volumes cannot be identified.
        Self::parse(&std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default())
    }

    /// Fields 4 and 5 of `/proc/self/mountinfo`. A later mount covers an earlier one.
    fn parse(mountinfo: &str) -> Self {
        Self(
            mountinfo
                .lines()
                .filter_map(|line| {
                    let mut fields = line.split(' ').skip(3);
                    let root = unescape_mountinfo(fields.next()?);
                    let mount_path = unescape_mountinfo(fields.next()?);
                    Some((mount_path, root))
                })
                .collect(),
        )
    }

    fn get(&self, mount_path: &str) -> Option<&str> {
        self.0.get(mount_path).map(String::as_str)
    }
}

/// The kernel escapes separators in paths. The backslash comes last so that it is not unescaped
/// into the start of another sequence.
fn unescape_mountinfo(field: &str) -> String {
    field
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn is_tracked(interface: &str) -> bool {
    matches!(
        interface,
        BLOCK_INTERFACE | DRIVE_INTERFACE | FILESYSTEM_INTERFACE
    )
}

fn string(value: &OwnedValue) -> Option<String> {
    <&str>::try_from(value).ok().map(str::to_string)
}

/// UDisks2 uses `/` for "no object".
fn object_path(value: &OwnedValue) -> Option<String> {
    <&ObjectPath<'_>>::try_from(value)
        .ok()
        .map(|path| path.as_str().to_string())
        .filter(|path| path != "/")
}

/// Mount points are NUL-terminated byte strings. Paths that are not UTF-8 cannot be stored.
fn mount_paths(value: &OwnedValue) -> Vec<String> {
    value
        .try_clone()
        .ok()
        .and_then(|value| Vec::<Vec<u8>>::try_from(value).ok())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|mut path| {
            if path.last() == Some(&0) {
                path.pop();
            }
            String::from_utf8(path).ok()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::model::{VolumeInfo, VolumeRemoval};
    use super::*;
    use zbus::zvariant::Value;

    const DRIVE: &str = "/org/freedesktop/UDisks2/drives/Card";
    const BLOCK: &str = "/org/freedesktop/UDisks2/block_devices/sdb1";
    const CLEARTEXT: &str = "/org/freedesktop/UDisks2/block_devices/dm_2d0";

    fn value<'a>(value: impl Into<Value<'a>>) -> OwnedValue {
        value.into().try_into().unwrap()
    }

    fn path_value(path: &str) -> OwnedValue {
        value(ObjectPath::try_from(path).unwrap())
    }

    fn mounts(paths: &[&str]) -> OwnedValue {
        value(
            paths
                .iter()
                .map(|path| [path.as_bytes(), b"\0"].concat())
                .collect::<Vec<_>>(),
        )
    }

    fn properties<const N: usize>(entries: [(&str, OwnedValue); N]) -> Properties {
        entries
            .into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect()
    }

    fn drive(removable: bool) -> Interfaces {
        HashMap::from([(
            DRIVE_INTERFACE.to_string(),
            properties([("Removable", value(removable))]),
        )])
    }

    fn filesystem(uuid: &str, drive: &str, mount_paths: &[&str]) -> Interfaces {
        HashMap::from([
            (
                BLOCK_INTERFACE.to_string(),
                properties([
                    ("IdUUID", value(uuid)),
                    ("IdLabel", value("EOS_DIGITAL")),
                    ("Drive", path_value(drive)),
                    ("CryptoBackingDevice", path_value("/")),
                ]),
            ),
            (
                FILESYSTEM_INTERFACE.to_string(),
                properties([("MountPoints", mounts(mount_paths))]),
            ),
        ])
    }

    fn snapshot(removable: bool, uuid: &str, mount_paths: &[&str]) -> UDisksObjects {
        UDisksObjects::from_snapshot(HashMap::from([
            (DRIVE.try_into().unwrap(), drive(removable)),
            (
                BLOCK.try_into().unwrap(),
                filesystem(uuid, DRIVE, mount_paths),
            ),
        ]))
    }

    fn signal<B>(path: &str, interface: &str, member: &str, body: &B) -> Message
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        Message::signal(path, interface, member)
            .unwrap()
            .build(body)
            .unwrap()
    }

    fn mount_points_changed(mount_paths: &[&str]) -> Message {
        signal(
            BLOCK,
            PROPERTIES_INTERFACE,
            "PropertiesChanged",
            &(
                FILESYSTEM_INTERFACE,
                properties([("MountPoints", mounts(mount_paths))]),
                Vec::<String>::new(),
            ),
        )
    }

    fn arrival(mount_path: &str) -> VolumeEvent {
        VolumeEvent::Arrival(VolumeInfo {
            volume_id: "1234-ABCD".to_string(),
            mount_path: mount_path.to_string(),
            display_name: "EOS_DIGITAL".to_string(),
        })
    }

    fn removal() -> VolumeEvent {
        VolumeEvent::Removal(VolumeRemoval::VolumeId("1234-ABCD".to_string()))
    }

    #[test]
    fn startup_snapshot_reports_a_mounted_removable_volume() {
        let objects = snapshot(true, "1234-ABCD", &["/media/user/EOS_DIGITAL"]);
        assert_eq!(
            MountedVolumes::default().reconcile(&objects.observed_volumes(&MountRoots::default())),
            [arrival("/media/user/EOS_DIGITAL")]
        );
    }

    #[test]
    fn ignores_fixed_drives_and_volumes_without_a_uuid() {
        for objects in [
            snapshot(false, "1234-ABCD", &["/mnt/fixed"]),
            snapshot(true, "", &["/media/user/raw"]),
        ] {
            assert!(MountedVolumes::default()
                .reconcile(&objects.observed_volumes(&MountRoots::default()))
                .is_empty());
        }
    }

    #[test]
    fn mount_signals_report_removal_arrival_and_path_changes() {
        let mut objects = snapshot(true, "1234-ABCD", &["/media/card"]);
        let mut volumes = MountedVolumes::default();
        volumes.reconcile(&objects.observed_volumes(&MountRoots::default()));

        for (mount_paths, expected) in [
            (&[][..], vec![removal()]),
            (&["/media/card"][..], vec![arrival("/media/card")]),
            (&["/media/card"][..], vec![]),
            (&["/media/card1"][..], vec![arrival("/media/card1")]),
        ] {
            let applied = objects.apply(&mount_points_changed(mount_paths)).unwrap();
            assert_eq!(applied, Applied::Updated);
            assert_eq!(
                volumes.reconcile(&objects.observed_volumes(&MountRoots::default())),
                expected
            );
        }
    }

    #[test]
    fn hotplug_signals_report_a_device_and_its_unplugging() {
        let mut objects = UDisksObjects::default();
        let mut volumes = MountedVolumes::default();
        for (path, interfaces) in [
            (DRIVE, drive(true)),
            (BLOCK, filesystem("1234-ABCD", DRIVE, &["/media/card"])),
        ] {
            let body = (ObjectPath::try_from(path).unwrap(), interfaces);
            objects
                .apply(&signal(
                    UDISKS_ROOT,
                    OBJECT_MANAGER_INTERFACE,
                    "InterfacesAdded",
                    &body,
                ))
                .unwrap();
        }
        assert_eq!(
            volumes.reconcile(&objects.observed_volumes(&MountRoots::default())),
            [arrival("/media/card")]
        );

        let body = (
            ObjectPath::try_from(BLOCK).unwrap(),
            vec![BLOCK_INTERFACE, FILESYSTEM_INTERFACE],
        );
        objects
            .apply(&signal(
                UDISKS_ROOT,
                OBJECT_MANAGER_INTERFACE,
                "InterfacesRemoved",
                &body,
            ))
            .unwrap();
        assert_eq!(
            volumes.reconcile(&objects.observed_volumes(&MountRoots::default())),
            [removal()]
        );
    }

    #[test]
    fn an_unlocked_encrypted_volume_uses_the_drive_that_backs_it() {
        let mut objects = snapshot(true, "luks-container", &[]);
        objects.add_interfaces(CLEARTEXT, &filesystem("1234-ABCD", "/", &["/media/card"]));
        objects.update_properties(
            CLEARTEXT,
            BLOCK_INTERFACE,
            &properties([("CryptoBackingDevice", path_value(BLOCK))]),
        );
        assert_eq!(
            MountedVolumes::default().reconcile(&objects.observed_volumes(&MountRoots::default())),
            [arrival("/media/card")]
        );
    }

    #[test]
    fn requests_a_snapshot_when_a_signal_does_not_carry_the_new_state() {
        let mut objects = snapshot(true, "1234-ABCD", &["/media/card"]);
        let invalidated = signal(
            BLOCK,
            PROPERTIES_INTERFACE,
            "PropertiesChanged",
            &(
                FILESYSTEM_INTERFACE,
                Properties::new(),
                vec!["MountPoints".to_string()],
            ),
        );
        assert_eq!(
            objects.apply(&invalidated).unwrap(),
            Applied::SnapshotRequired
        );

        for (new_owner, expected) in [("", Applied::Updated), (":1.9", Applied::SnapshotRequired)] {
            let owner_changed = signal(
                "/org/freedesktop/DBus",
                DBUS_SERVICE,
                "NameOwnerChanged",
                &(UDISKS_SERVICE, ":1.5", new_owner),
            );
            assert_eq!(objects.apply(&owner_changed).unwrap(), expected);
        }
    }

    #[test]
    fn ignores_every_volume_of_the_drive_the_system_runs_from() {
        for system_mount in ["/", "/boot/firmware", "/home"] {
            let mut objects = snapshot(true, "1234-ABCD", &[system_mount]);
            objects.add_interfaces(
                "/org/freedesktop/UDisks2/block_devices/sdb2",
                &filesystem("5678-EF01", DRIVE, &["/mnt/data"]),
            );
            assert!(objects.observed_volumes(&MountRoots::default()).is_empty());
        }
    }

    fn btrfs(mount_paths: &[&str]) -> UDisksObjects {
        let mut objects = snapshot(true, "1234-ABCD", mount_paths);
        objects.update_properties(
            BLOCK,
            BLOCK_INTERFACE,
            &properties([("IdType", value("btrfs"))]),
        );
        objects
    }

    #[test]
    fn btrfs_subvolumes_are_separate_volumes() {
        let roots = MountRoots::parse(
            "31 1 0:50 /@photos /mnt/photos rw - btrfs /dev/sdb1 rw\n\
             32 1 0:50 /@backup /mnt/backup rw - btrfs /dev/sdb1 rw\n",
        );
        let mut volumes = MountedVolumes::default();
        let both = btrfs(&["/mnt/backup", "/mnt/photos"]).observed_volumes(&roots);
        assert_eq!(volumes.reconcile(&both).len(), 2);

        let backup = btrfs(&["/mnt/backup"]).observed_volumes(&roots);
        assert_eq!(
            volumes.reconcile(&backup),
            [VolumeEvent::Removal(VolumeRemoval::VolumeId(
                "1234-ABCD:/@photos".to_string()
            ))]
        );
    }

    #[test]
    fn a_btrfs_volume_with_an_unknown_subvolume_is_ignored() {
        assert!(btrfs(&["/mnt/photos"])
            .observed_volumes(&MountRoots::default())
            .is_empty());
    }

    #[test]
    fn a_bind_mounted_directory_is_not_the_volume() {
        let roots = MountRoots::parse(
            "31 1 8:17 / /media/My\\040Card rw - vfat /dev/sdb1 rw\n\
             32 1 8:17 /DCIM /mnt/dcim rw - vfat /dev/sdb1 rw\n",
        );
        let objects = snapshot(true, "1234-ABCD", &["/mnt/dcim", "/media/My Card"]);
        assert_eq!(
            MountedVolumes::default().reconcile(&objects.observed_volumes(&roots)),
            [arrival("/media/My Card")]
        );
    }
}
