//! Removable-volume monitoring through macOS Disk Arbitration.

use super::disk_description::DiskDescription;
use super::model::VolumeEvent;
use super::monitor::RemovableMediaMonitor;
use super::mounted::{MountedVolumes, ObservedVolume};
use objc2_core_foundation::{
    kCFRunLoopDefaultMode, CFArray, CFBoolean, CFDictionary, CFRetained, CFRunLoop, CFString,
    CFType, CFURL, CFUUID,
};
use objc2_disk_arbitration::{
    kDADiskDescriptionDeviceInternalKey, kDADiskDescriptionDeviceProtocolKey,
    kDADiskDescriptionMediaEjectableKey, kDADiskDescriptionMediaRemovableKey,
    kDADiskDescriptionVolumeNameKey, kDADiskDescriptionVolumeNetworkKey,
    kDADiskDescriptionVolumePathKey, kDADiskDescriptionVolumeUUIDKey, DADisk,
    DARegisterDiskAppearedCallback, DARegisterDiskDescriptionChangedCallback,
    DARegisterDiskDisappearedCallback, DASession,
};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{c_void, CStr};
use std::ptr::NonNull;
use tokio::sync::mpsc::Sender;

#[derive(Default)]
pub struct MacOsRemovableMediaMonitor;

impl RemovableMediaMonitor for MacOsRemovableMediaMonitor {
    fn start(&self, tx: Sender<VolumeEvent>) -> Result<(), String> {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("lymic-device-monitor".to_string())
            .spawn(move || run_disk_arbitration_loop(tx, ready_tx))
            .map_err(|error| error.to_string())?;
        ready_rx
            .recv()
            .map_err(|_| "Disk Arbitration monitor stopped during startup".to_string())?
    }
}

/// State of the monitor thread. Disk Arbitration calls back only on that thread's run loop.
struct DiskMonitor {
    tx: Sender<VolumeEvent>,
    disks: BTreeMap<String, ObservedVolume>,
    volumes: MountedVolumes,
}

impl DiskMonitor {
    fn update(&mut self, bsd_name: String, disk: Option<ObservedVolume>) {
        match disk {
            Some(disk) => self.disks.insert(bsd_name, disk),
            None => self.disks.remove(&bsd_name),
        };
        for event in self.volumes.reconcile(&self.disks) {
            let _ = self.tx.blocking_send(event);
        }
    }
}

fn run_disk_arbitration_loop(
    tx: Sender<VolumeEvent>,
    ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    let monitor = RefCell::new(DiskMonitor {
        tx,
        disks: BTreeMap::new(),
        volumes: MountedVolumes::default(),
    });
    let context = (&raw const monitor).cast_mut().cast::<c_void>();

    // SAFETY: `None` selects the default allocator.
    let session = unsafe { DASession::new(None) };
    // SAFETY: reading a constant exported by Core Foundation.
    let mode = unsafe { kCFRunLoopDefaultMode };
    let (Some(session), Some(run_loop), Some(mode)) = (session, CFRunLoop::current(), mode) else {
        let _ = ready.send(Err(
            "Could not create a Disk Arbitration session".to_string()
        ));
        return;
    };

    // SAFETY: the callbacks match the registered signatures and run only on this thread's run loop.
    // `monitor` outlives them: the session is unscheduled before this function returns.
    unsafe {
        // Registration also reports every disk that already exists, which seeds mounted volumes.
        DARegisterDiskAppearedCallback(&session, None, Some(disk_appeared), context);
        DARegisterDiskDescriptionChangedCallback(
            &session,
            None,
            None,
            Some(disk_description_changed),
            context,
        );
        DARegisterDiskDisappearedCallback(&session, None, Some(disk_disappeared), context);
        session.schedule_with_run_loop(&run_loop, mode);
    }
    let _ = ready.send(Ok(()));

    CFRunLoop::run();

    // SAFETY: the session was scheduled on this run loop and mode above.
    unsafe { session.unschedule_from_run_loop(&run_loop, mode) };
}

unsafe extern "C-unwind" fn disk_appeared(disk: NonNull<DADisk>, context: *mut c_void) {
    // SAFETY: Disk Arbitration passes a valid disk and the registered context.
    unsafe { update_disk(disk.as_ref(), context, true) }
}

/// Mounting, unmounting and renaming change the description of a disk that stays present.
unsafe extern "C-unwind" fn disk_description_changed(
    disk: NonNull<DADisk>,
    _changed_keys: NonNull<CFArray>,
    context: *mut c_void,
) {
    // SAFETY: as in `disk_appeared`.
    unsafe { update_disk(disk.as_ref(), context, true) }
}

unsafe extern "C-unwind" fn disk_disappeared(disk: NonNull<DADisk>, context: *mut c_void) {
    // SAFETY: as in `disk_appeared`.
    unsafe { update_disk(disk.as_ref(), context, false) }
}

/// # Safety
///
/// `context` must point to the live `RefCell<DiskMonitor>` of the current thread.
unsafe fn update_disk(disk: &DADisk, context: *mut c_void, present: bool) {
    // SAFETY: upheld by the caller.
    let monitor = unsafe { &*context.cast::<RefCell<DiskMonitor>>() };
    // SAFETY: the name is owned by `disk` and copied before `disk` is released.
    let bsd_name = unsafe { disk.bsd_name() };
    if bsd_name.is_null() {
        // Network volumes have no BSD device.
        return;
    }
    // SAFETY: a non-null BSD name is a NUL-terminated string.
    let bsd_name = unsafe { CStr::from_ptr(bsd_name) }
        .to_string_lossy()
        .into_owned();
    let observed = if present {
        describe(disk).map(ObservedVolume::from)
    } else {
        None
    };
    monitor.borrow_mut().update(bsd_name, observed);
}

fn describe(disk: &DADisk) -> Option<DiskDescription> {
    // SAFETY: `disk` is a valid disk, and its description maps CFString keys to CF objects.
    let description = unsafe {
        CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(disk.description()?)
    };
    let boolean = |key: &CFString| {
        description
            .get(key)
            .and_then(|value| value.downcast_ref::<CFBoolean>().map(CFBoolean::as_bool))
    };
    let string = |key: &CFString| {
        description
            .get(key)
            .and_then(|value| value.downcast_ref::<CFString>().map(ToString::to_string))
    };

    // SAFETY: reading constants exported by Disk Arbitration.
    unsafe {
        Some(DiskDescription {
            media_removable: boolean(kDADiskDescriptionMediaRemovableKey).unwrap_or(false),
            media_ejectable: boolean(kDADiskDescriptionMediaEjectableKey).unwrap_or(false),
            device_internal: boolean(kDADiskDescriptionDeviceInternalKey),
            device_protocol: string(kDADiskDescriptionDeviceProtocolKey),
            volume_network: boolean(kDADiskDescriptionVolumeNetworkKey).unwrap_or(false),
            volume_uuid: description
                .get(kDADiskDescriptionVolumeUUIDKey)
                .and_then(|value| CFUUID::new_string(None, value.downcast_ref::<CFUUID>()))
                .map(|uuid| uuid.to_string()),
            volume_name: string(kDADiskDescriptionVolumeNameKey),
            volume_path: description
                .get(kDADiskDescriptionVolumePathKey)
                .and_then(|value| value.downcast_ref::<CFURL>()?.to_file_path())
                .and_then(|path| path.into_os_string().into_string().ok()),
        })
    }
}
