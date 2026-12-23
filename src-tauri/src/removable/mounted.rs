//! Turns a platform's view of its disks into normalized volume events.
//!
//! macOS and Linux both report disks and mounts as separate, repeated and overlapping changes. Each
//! adapter keeps its current view as [`ObservedVolume`]s and reconciles it here, which filters out
//! what is not a Removable Watched Folder candidate and emits only actual transitions.

use super::model::{VolumeEvent, VolumeInfo, VolumeRemoval};
use std::collections::BTreeMap;

const FALLBACK_DISPLAY_NAME: &str = "Removable Volume";

/// A disk as one platform source (a BSD disk, a UDisks2 object) currently describes it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ObservedVolume {
    pub(crate) removable: bool,
    /// The filesystem UUID the operating system reports. Never derived from anything else.
    pub(crate) volume_id: Option<String>,
    pub(crate) label: Option<String>,
    pub(crate) mount_paths: Vec<String>,
}

impl ObservedVolume {
    fn mounted_volumes(&self) -> Vec<VolumeInfo> {
        let volume_id = self.volume_id.as_deref().map(str::trim).unwrap_or_default();
        if !self.removable || volume_id.is_empty() {
            return Vec::new();
        }
        let display_name = match self.label.as_deref().map(str::trim) {
            Some(label) if !label.is_empty() => label,
            _ => FALLBACK_DISPLAY_NAME,
        };

        self.mount_paths
            .iter()
            // A system booted from removable media mounts it at the root, which contains every
            // folder on the machine.
            .filter(|path| !path.is_empty() && path.as_str() != "/")
            .map(|path| VolumeInfo {
                volume_id: volume_id.to_string(),
                mount_path: path.clone(),
                display_name: display_name.to_string(),
            })
            .collect()
    }
}

/// The volumes last reported to the coordinator, by volume ID.
#[derive(Debug, Default)]
pub(crate) struct MountedVolumes {
    reported: BTreeMap<String, VolumeInfo>,
}

impl MountedVolumes {
    /// Compares the complete current view, keyed by platform source, with what was last reported.
    ///
    /// A volume that moved to another mount path is reported as an arrival only, because the
    /// coordinator remaps from the old path. Several sources or mounts can carry one volume ID
    /// (cloned cards, bind mounts): the reported mount stays in place for as long as it exists.
    pub(crate) fn reconcile(
        &mut self,
        observed: &BTreeMap<String, ObservedVolume>,
    ) -> Vec<VolumeEvent> {
        let mut mounted: BTreeMap<String, Vec<VolumeInfo>> = BTreeMap::new();
        for volume in observed.values().flat_map(ObservedVolume::mounted_volumes) {
            mounted
                .entry(volume.volume_id.clone())
                .or_default()
                .push(volume);
        }

        let mut events = Vec::new();
        self.reported.retain(|volume_id, _| {
            let still_mounted = mounted.contains_key(volume_id);
            if !still_mounted {
                events.push(VolumeEvent::Removal(VolumeRemoval::VolumeId(
                    volume_id.clone(),
                )));
            }
            still_mounted
        });

        for (volume_id, mounts) in mounted {
            let unchanged = self.reported.get(&volume_id).is_some_and(|reported| {
                mounts
                    .iter()
                    .any(|mount| mount.mount_path == reported.mount_path)
            });
            if unchanged {
                continue;
            }
            if let Some(volume) = mounts.into_iter().next() {
                self.reported.insert(volume_id, volume.clone());
                events.push(VolumeEvent::Arrival(volume));
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(mount_paths: &[&str]) -> ObservedVolume {
        ObservedVolume {
            removable: true,
            volume_id: Some("1234-ABCD".to_string()),
            label: Some("EOS_DIGITAL".to_string()),
            mount_paths: mount_paths.iter().map(|path| path.to_string()).collect(),
        }
    }

    fn view(volumes: &[(&str, ObservedVolume)]) -> BTreeMap<String, ObservedVolume> {
        volumes
            .iter()
            .map(|(source, volume)| (source.to_string(), volume.clone()))
            .collect()
    }

    fn arrival(mount_path: &str) -> VolumeEvent {
        VolumeEvent::Arrival(VolumeInfo {
            volume_id: "1234-ABCD".to_string(),
            mount_path: mount_path.to_string(),
            display_name: "EOS_DIGITAL".to_string(),
        })
    }

    fn removal(volume_id: &str) -> VolumeEvent {
        VolumeEvent::Removal(VolumeRemoval::VolumeId(volume_id.to_string()))
    }

    #[test]
    fn reports_a_mounted_volume_once() {
        let mut volumes = MountedVolumes::default();
        let mounted = view(&[("disk", card(&["/media/card"]))]);

        assert_eq!(volumes.reconcile(&mounted), [arrival("/media/card")]);
        assert!(volumes.reconcile(&mounted).is_empty());
    }

    #[test]
    fn reports_unmount_and_remount() {
        let mut volumes = MountedVolumes::default();
        volumes.reconcile(&view(&[("disk", card(&["/media/card"]))]));

        assert_eq!(
            volumes.reconcile(&view(&[("disk", card(&[]))])),
            [removal("1234-ABCD")]
        );
        assert!(volumes.reconcile(&view(&[])).is_empty());
        assert_eq!(
            volumes.reconcile(&view(&[("other", card(&["/media/card1"]))])),
            [arrival("/media/card1")]
        );
    }

    #[test]
    fn reports_a_changed_mount_path_as_an_arrival() {
        let mut volumes = MountedVolumes::default();
        volumes.reconcile(&view(&[("disk", card(&["/media/card"]))]));

        assert_eq!(
            volumes.reconcile(&view(&[("disk", card(&["/media/moved"]))])),
            [arrival("/media/moved")]
        );
    }

    #[test]
    fn ignores_volumes_that_do_not_qualify() {
        let fixed = ObservedVolume {
            removable: false,
            ..card(&["/media/fixed"])
        };
        let without_uuid = ObservedVolume {
            volume_id: None,
            ..card(&["/media/no-uuid"])
        };
        let blank_uuid = ObservedVolume {
            volume_id: Some(" ".to_string()),
            ..card(&["/media/blank-uuid"])
        };

        assert!(MountedVolumes::default()
            .reconcile(&view(&[
                ("fixed", fixed),
                ("without-uuid", without_uuid),
                ("blank-uuid", blank_uuid),
                ("unmounted", card(&[])),
                ("system-root", card(&["/"])),
            ]))
            .is_empty());
    }

    #[test]
    fn uses_a_generic_name_for_an_unlabelled_volume() {
        for label in [None, Some("  ".to_string())] {
            let unlabelled = ObservedVolume {
                label,
                ..card(&["/media/card"])
            };
            let events = MountedVolumes::default().reconcile(&view(&[("disk", unlabelled)]));
            assert!(matches!(
                events.as_slice(),
                [VolumeEvent::Arrival(volume)] if volume.display_name == FALLBACK_DISPLAY_NAME
            ));
        }
    }

    #[test]
    fn a_second_mount_of_the_same_volume_takes_over_only_when_the_first_is_gone() {
        let mut volumes = MountedVolumes::default();
        volumes.reconcile(&view(&[("b", card(&["/media/card"]))]));

        assert!(volumes
            .reconcile(&view(&[
                ("a", card(&["/media/clone"])),
                ("b", card(&["/media/card"])),
            ]))
            .is_empty());
        assert_eq!(
            volumes.reconcile(&view(&[("a", card(&["/media/clone"]))])),
            [arrival("/media/clone")]
        );
    }

    #[test]
    fn a_reformatted_volume_is_removed_before_its_new_identity_arrives() {
        let mut volumes = MountedVolumes::default();
        let old = ObservedVolume {
            volume_id: Some("FFFF-0000".to_string()),
            ..card(&["/media/card"])
        };
        volumes.reconcile(&view(&[("disk", old)]));

        assert_eq!(
            volumes.reconcile(&view(&[("disk", card(&["/media/card"]))])),
            [removal("FFFF-0000"), arrival("/media/card")]
        );
    }
}
