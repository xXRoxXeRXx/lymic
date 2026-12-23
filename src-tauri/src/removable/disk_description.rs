//! Interprets a macOS Disk Arbitration disk description, kept free of framework types so that its
//! rules are tested on every platform.

use super::mounted::ObservedVolume;

#[derive(Debug, Clone, Default)]
pub(crate) struct DiskDescription {
    pub(crate) media_removable: bool,
    pub(crate) media_ejectable: bool,
    pub(crate) device_internal: Option<bool>,
    pub(crate) device_protocol: Option<String>,
    pub(crate) volume_network: bool,
    pub(crate) volume_uuid: Option<String>,
    pub(crate) volume_name: Option<String>,
    pub(crate) volume_path: Option<String>,
}

impl DiskDescription {
    /// Cards and sticks have removable media. External drives usually report fixed media, so they
    /// are recognized by being ejectable or by their external device.
    fn is_removable(&self) -> bool {
        // Mounted disk images are ejectable too, but they are files rather than media.
        let is_disk_image = matches!(
            self.device_protocol.as_deref(),
            Some("Virtual Interface" | "Disk Image")
        );
        !self.volume_network
            && !is_disk_image
            && (self.media_removable || self.media_ejectable || self.device_internal == Some(false))
    }
}

impl From<DiskDescription> for ObservedVolume {
    fn from(description: DiskDescription) -> Self {
        Self {
            removable: description.is_removable(),
            volume_id: description.volume_uuid,
            label: description.volume_name,
            mount_paths: description
                .volume_path
                .into_iter()
                // The volumes of a macOS installation booted from an external drive.
                .filter(|path| !path.starts_with("/System/Volumes/"))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sd_card() -> DiskDescription {
        DiskDescription {
            media_removable: true,
            media_ejectable: true,
            device_internal: Some(true),
            device_protocol: Some("Secure Digital".to_string()),
            volume_network: false,
            volume_uuid: Some("0E239BC6-F960-3107-89CF-1C97F78BB46B".to_string()),
            volume_name: Some("EOS_DIGITAL".to_string()),
            volume_path: Some("/Volumes/EOS_DIGITAL".to_string()),
        }
    }

    #[test]
    fn maps_a_card_in_a_built_in_reader() {
        assert_eq!(
            ObservedVolume::from(sd_card()),
            ObservedVolume {
                removable: true,
                volume_id: Some("0E239BC6-F960-3107-89CF-1C97F78BB46B".to_string()),
                label: Some("EOS_DIGITAL".to_string()),
                mount_paths: vec!["/Volumes/EOS_DIGITAL".to_string()],
            }
        );
    }

    #[test]
    fn an_external_drive_with_fixed_media_is_removable() {
        let external = DiskDescription {
            media_removable: false,
            media_ejectable: false,
            device_internal: Some(false),
            device_protocol: Some("USB".to_string()),
            ..sd_card()
        };
        assert!(ObservedVolume::from(external).removable);
    }

    #[test]
    fn internal_network_and_disk_image_volumes_are_not_removable() {
        let internal = DiskDescription {
            media_removable: false,
            media_ejectable: false,
            ..sd_card()
        };
        let unknown_device = DiskDescription {
            device_internal: None,
            ..internal.clone()
        };
        let network = DiskDescription {
            volume_network: true,
            ..sd_card()
        };
        let disk_image = DiskDescription {
            device_internal: Some(false),
            device_protocol: Some("Virtual Interface".to_string()),
            ..sd_card()
        };
        for description in [internal, unknown_device, network, disk_image] {
            assert!(!ObservedVolume::from(description).removable);
        }
    }

    #[test]
    fn an_unmounted_or_system_volume_has_no_mount_path() {
        for volume_path in [None, Some("/System/Volumes/Data".to_string())] {
            let description = DiskDescription {
                volume_path,
                ..sd_card()
            };
            assert!(ObservedVolume::from(description).mount_paths.is_empty());
        }
    }
}
