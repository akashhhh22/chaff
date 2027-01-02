//! Step 5 Acceptance Tests for Social Mode (`REQ-SOC-001..003`).

use std::path::PathBuf;

use chaff_core::{
    CameraExif, FolderOrigin, MediaId, MediaItem, PerceptualHash, SocialApp, SocialSubGroup,
    classify_social,
};

fn optical_exif() -> CameraExif {
    CameraExif {
        make: Some("Samsung".to_owned()),
        model: Some("SM-A556E".to_owned()),
        captured_at_unix_secs: Some(1_800_000_000),
        exposure_time_num_den: Some((1, 250)),
        f_number_tenths: Some(18),
        iso: Some(80),
        flash_fired: Some(false),
        orientation: Some(1),
    }
}

fn make_item(path_str: &str, exif: Option<CameraExif>) -> MediaItem {
    let path = PathBuf::from(path_str);
    let size = 123_456u64;
    let id = MediaId::from_path_and_size(&path, size);
    let origin = FolderOrigin::from_path(&path);
    MediaItem::new(
        id,
        path,
        size,
        1_800_000_000,
        (1080, 1350),
        origin,
        exif,
        [0x11; 32],
        PerceptualHash::new(1, 2),
    )
}

#[test]
fn req_soc_001_detects_all_supported_social_apps_from_reliable_paths() {
    let cases = [
        (
            "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/IMG-20261231-WA0012.jpg",
            SocialApp::WhatsApp,
            SocialSubGroup::Received,
        ),
        (
            "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/Sent/IMG-20261231-WA0013.jpg",
            SocialApp::WhatsApp,
            SocialSubGroup::Sent,
        ),
        (
            "Android/media/com.whatsapp/WhatsApp/Media/.Statuses/status_abc.jpg",
            SocialApp::WhatsApp,
            SocialSubGroup::StatusOrStorySave,
        ),
        (
            "Pictures/Instagram/IMG_20261231_120000_123.jpg",
            SocialApp::Instagram,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Telegram/IMG_20261231.jpg",
            SocialApp::Telegram,
            SocialSubGroup::Received,
        ),
        (
            "DCIM/Snapchat/Snapchat-987654321.jpg",
            SocialApp::Snapchat,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Reddit/RDT_20261231_140000.jpg",
            SocialApp::Reddit,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Twitter/20261231_150000.jpg",
            SocialApp::TwitterX,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/X/post_01.jpg",
            SocialApp::TwitterX,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Facebook/FB_IMG_1798650000000.jpg",
            SocialApp::Facebook,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Messenger/received_123456.jpg",
            SocialApp::Messenger,
            SocialSubGroup::Received,
        ),
        (
            "Android/media/com.facebook.orca/Messenger/clip.jpg",
            SocialApp::Messenger,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Discord/attachment_01.png",
            SocialApp::Discord,
            SocialSubGroup::Other,
        ),
        (
            "Pictures/Threads/post_99.jpg",
            SocialApp::OtherSocial,
            SocialSubGroup::Other,
        ),
    ];

    for (path, expected_app, expected_sub) in cases {
        let item = make_item(path, None);
        let cls = classify_social(&item, false, false)
            .unwrap_or_else(|| panic!("expected social classification for {path}"));
        assert_eq!(cls.app, expected_app, "wrong app for {path}");
        assert_eq!(cls.sub_group, expected_sub, "wrong sub_group for {path}");
        assert!(!cls.is_duplicate_or_forward);
    }
}

#[test]
fn req_soc_001_samsung_chat_screenshots_and_repeated_forward_clusters() {
    let wa_shot = make_item(
        "DCIM/Screenshots/Screenshot_20261231_140512_WhatsApp.jpg",
        None,
    );
    let cls_shot = classify_social(&wa_shot, false, true).expect("WhatsApp chat screenshot");
    assert_eq!(cls_shot.app, SocialApp::WhatsApp);
    assert_eq!(cls_shot.sub_group, SocialSubGroup::ChatScreenshot);

    let ig_shot = make_item(
        "Pictures/Screenshots/Screenshot_20261231_151000_Instagram.png",
        None,
    );
    let cls_ig = classify_social(&ig_shot, true, true).expect("Instagram chat screenshot");
    assert_eq!(cls_ig.app, SocialApp::Instagram);
    assert_eq!(cls_ig.sub_group, SocialSubGroup::ChatScreenshot);
    assert!(cls_ig.is_duplicate_or_forward);

    // Non-sent, non-status duplicate cluster item -> RepeatedForward
    let fwd = make_item("WhatsApp Images/IMG-20261231-WA0099.jpg", None);
    let cls_fwd = classify_social(&fwd, true, false).expect("repeated forward");
    assert_eq!(cls_fwd.app, SocialApp::WhatsApp);
    assert_eq!(cls_fwd.sub_group, SocialSubGroup::RepeatedForward);
    assert!(cls_fwd.is_duplicate_or_forward);

    // Sent folder keeps Sent identity while still marking duplicate/forward flag
    let sent_dup = make_item("WhatsApp Images/Sent/IMG-20261231-WA0088.jpg", None);
    let cls_sent = classify_social(&sent_dup, true, false).expect("sent dup");
    assert_eq!(cls_sent.app, SocialApp::WhatsApp);
    assert_eq!(cls_sent.sub_group, SocialSubGroup::Sent);
    assert!(cls_sent.is_duplicate_or_forward);
}

#[test]
fn req_soc_001_generic_folders_are_not_guessed_as_social() {
    for path in [
        "Pictures/vacation_01.jpg",
        "Downloads/receipt.png",
        "Documents/scan.jpg",
    ] {
        let item = make_item(path, None);
        assert!(
            classify_social(&item, false, false).is_none(),
            "generic path must not be guessed as social: {path}"
        );
    }
}

#[test]
fn req_soc_002_camera_origin_and_optical_exif_never_enter_social_mode() {
    // 1. DCIM/Camera original even with misleading social-like filename
    let cam_wa_name = make_item("DCIM/Camera/IMG-20261231-WA0001.jpg", None);
    assert_eq!(cam_wa_name.origin, FolderOrigin::Camera);
    assert!(classify_social(&cam_wa_name, true, false).is_none());

    // 2. Optical EXIF camera original copied into WhatsApp or Instagram folder
    let exif_in_wa = make_item(
        "WhatsApp Images/IMG_20261231_REAL_CAM.jpg",
        Some(optical_exif()),
    );
    assert!(classify_social(&exif_in_wa, true, false).is_none());

    let exif_in_snap = make_item(
        "DCIM/Snapchat/Snapchat-12345.jpg",
        Some(optical_exif()),
    );
    assert!(classify_social(&exif_in_snap, false, false).is_none());

    // 3. Real non-EXIF DCIM/Snapchat save MUST NOT be mislabeled as FolderOrigin::Camera
    let snap_save = make_item("DCIM/Snapchat/Snapchat-12345.jpg", None);
    assert_ne!(snap_save.origin, FolderOrigin::Camera);
    let cls = classify_social(&snap_save, false, false).expect("non-EXIF Snapchat save");
    assert_eq!(cls.app, SocialApp::Snapchat);
}

#[test]
fn req_soc_001_poster_or_flyer_subgroup_classified_for_social_graphics() {
    let poster = make_item("WhatsApp Images/IMG-20270102-WA0505.jpg", None);
    let cls = chaff_core::classify_social_with_hints(&poster, false, false, true)
        .expect("WhatsApp poster classification");
    assert_eq!(cls.app, SocialApp::WhatsApp);
    assert_eq!(cls.sub_group, SocialSubGroup::PosterOrFlyer);
    assert_eq!(cls.sub_group.display_name(), "Posters & Flyers");

    // Sent / ChatScreenshot remain more specific than PosterOrFlyer
    let sent_poster = make_item("WhatsApp Images/Sent/IMG-20270102-WA0506.jpg", None);
    let cls_sent = chaff_core::classify_social_with_hints(&sent_poster, false, false, true)
        .expect("Sent poster");
    assert_eq!(cls_sent.sub_group, SocialSubGroup::Sent);

    // Camera original NEVER becomes PosterOrFlyer in Social mode
    let cam_poster = make_item("DCIM/Camera/IMG_20270102_POSTER.jpg", Some(optical_exif()));
    assert!(chaff_core::classify_social_with_hints(&cam_poster, false, false, true).is_none());
}
