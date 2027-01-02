//! Reliable social-app and sub-group classification (`REQ-SOC-001..003`).

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::model::{CameraExif, FolderOrigin, MediaItem};

/// Social or messaging app identified strictly from reliable path/filename evidence (`REQ-SOC-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SocialApp {
    WhatsApp,
    Instagram,
    Telegram,
    Snapchat,
    Reddit,
    TwitterX,
    Facebook,
    Messenger,
    Discord,
    OtherSocial,
}

impl SocialApp {
    /// Human-readable app name suitable for filter chips and badges.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::WhatsApp => "WhatsApp",
            Self::Instagram => "Instagram",
            Self::Telegram => "Telegram",
            Self::Snapchat => "Snapchat",
            Self::Reddit => "Reddit",
            Self::TwitterX => "Twitter / X",
            Self::Facebook => "Facebook",
            Self::Messenger => "Messenger",
            Self::Discord => "Discord",
            Self::OtherSocial => "Other Social",
        }
    }
}

/// Sub-group inside a [`SocialApp`] derived ONLY from reliable folder/filename/cluster evidence (`REQ-SOC-001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SocialSubGroup {
    Received,
    Sent,
    RepeatedForward,
    StatusOrStorySave,
    ChatScreenshot,
    PosterOrFlyer,
    Other,
}

impl SocialSubGroup {
    /// Human-readable sub-group label suitable for filter chips and badges.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Received => "Received",
            Self::Sent => "Sent",
            Self::RepeatedForward => "Repeated Forward",
            Self::StatusOrStorySave => "Status / Story",
            Self::ChatScreenshot => "Chat Screenshot",
            Self::PosterOrFlyer => "Posters & Flyers",
            Self::Other => "Other",
        }
    }
}

/// Classification outcome for a non-camera social media asset (`REQ-SOC-001..002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialClassification {
    pub app: SocialApp,
    pub sub_group: SocialSubGroup,
    pub is_duplicate_or_forward: bool,
    pub evidence: String,
}

/// Returns `true` when `seg` is a dedicated social-app folder segment (so `DCIM/Snapchat/` is not
/// mistaken for a `Camera` original directory while `DCIM/Camera/` stays protected).
pub(crate) fn is_social_folder_segment(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "instagram"
            | "com.instagram.android"
            | "snapchat"
            | "reddit"
            | "twitter"
            | "com.twitter.android"
            | "facebook"
            | "com.facebook.katana"
            | "messenger"
            | "com.facebook.orca"
            | "discord"
            | "com.discord"
            | "threads"
            | "pinterest"
            | "tiktok"
            | "wechat"
            | "viber"
            | "line"
    ) || lower.contains("whatsapp")
        || lower.contains("telegram")
        || lower.contains("instagram")
        || lower.contains("snapchat")
        || lower.contains("messenger")
        || lower.contains("fb messenger")
        || lower.contains("discord")
}

fn detect_app_from_folders(segments: &[String]) -> Option<(SocialApp, &'static str)> {
    for (idx, seg) in segments.iter().enumerate() {
        let s = seg.as_str();
        if s == "org.telegram.messenger" {
            return Some((SocialApp::Telegram, "Telegram folder"));
        }
        // Check Messenger before Facebook because package names like `com.facebook.orca` contain "facebook".
        if s.contains("messenger") || s == "com.facebook.orca" {
            return Some((SocialApp::Messenger, "Messenger folder"));
        }
        if s.contains("whatsapp") {
            return Some((SocialApp::WhatsApp, "WhatsApp folder"));
        }
        if s.contains("instagram") {
            return Some((SocialApp::Instagram, "Instagram folder"));
        }
        if s.contains("telegram") {
            return Some((SocialApp::Telegram, "Telegram folder"));
        }
        if s.contains("snapchat") {
            return Some((SocialApp::Snapchat, "Snapchat folder"));
        }
        if s == "reddit" || s.contains("com.reddit.") {
            return Some((SocialApp::Reddit, "Reddit folder"));
        }
        if s == "twitter" || s == "com.twitter.android" {
            return Some((SocialApp::TwitterX, "Twitter/X folder"));
        }
        if s == "x"
            && idx > 0
            && matches!(
                segments[idx - 1].as_str(),
                "pictures" | "dcim" | "download" | "downloads" | "media"
            )
        {
            return Some((SocialApp::TwitterX, "X folder"));
        }
        if s == "facebook" || s == "com.facebook.katana" {
            return Some((SocialApp::Facebook, "Facebook folder"));
        }
        if s.contains("discord") {
            return Some((SocialApp::Discord, "Discord folder"));
        }
        if matches!(
            s,
            "threads" | "pinterest" | "tiktok" | "wechat" | "viber" | "line" | "social"
        ) {
            return Some((SocialApp::OtherSocial, "Social app folder"));
        }
    }
    None
}

fn detect_app_from_filename(stem_lower: &str) -> Option<(SocialApp, &'static str)> {
    if (stem_lower.starts_with("img-") && stem_lower.contains("-wa"))
        || (stem_lower.starts_with("stk-") && stem_lower.contains("-wa"))
    {
        return Some((SocialApp::WhatsApp, "WhatsApp filename"));
    }
    if stem_lower.starts_with("fb_img_") {
        return Some((SocialApp::Facebook, "Facebook filename"));
    }
    if stem_lower.starts_with("snapchat-") {
        return Some((SocialApp::Snapchat, "Snapchat filename"));
    }
    if stem_lower.starts_with("rdt_") {
        return Some((SocialApp::Reddit, "Reddit filename"));
    }

    // OEM Android (e.g. Samsung One UI) app-tagged screenshots: `Screenshot_YYYYMMDD_HHMMSS_<App>`.
    let is_screenshot_stem = stem_lower.starts_with("screenshot")
        || stem_lower.starts_with("screen_shot")
        || stem_lower.starts_with("screen shot")
        || stem_lower.starts_with("screen-");
    if is_screenshot_stem {
        let suffix = stem_lower
            .rsplit(['_', '-', ' '])
            .next()
            .unwrap_or_default();
        return match suffix {
            "whatsapp" => Some((SocialApp::WhatsApp, "WhatsApp screenshot")),
            "instagram" => Some((SocialApp::Instagram, "Instagram screenshot")),
            "telegram" => Some((SocialApp::Telegram, "Telegram screenshot")),
            "snapchat" => Some((SocialApp::Snapchat, "Snapchat screenshot")),
            "reddit" => Some((SocialApp::Reddit, "Reddit screenshot")),
            "twitter" | "x" => Some((SocialApp::TwitterX, "Twitter/X screenshot")),
            "facebook" => Some((SocialApp::Facebook, "Facebook screenshot")),
            "messenger" => Some((SocialApp::Messenger, "Messenger screenshot")),
            "discord" => Some((SocialApp::Discord, "Discord screenshot")),
            "threads" => Some((SocialApp::OtherSocial, "Social app screenshot")),
            _ => None,
        };
    }

    None
}

fn detect_sub_group(
    segments: &[String],
    stem_lower: &str,
    app: SocialApp,
    is_repeated_forward: bool,
    is_screenshot_item: bool,
    is_poster_or_flyer: bool,
) -> SocialSubGroup {
    if is_screenshot_item
        || stem_lower.starts_with("screenshot")
        || stem_lower.starts_with("screen_shot")
        || stem_lower.starts_with("screen shot")
        || stem_lower.starts_with("screen-")
    {
        return SocialSubGroup::ChatScreenshot;
    }

    if segments.iter().any(|s| s == "sent") {
        return SocialSubGroup::Sent;
    }

    if segments
        .iter()
        .any(|s| matches!(s.as_str(), "status" | "statuses" | ".statuses" | "story" | "stories"))
        || stem_lower.starts_with("status_")
        || stem_lower.starts_with("story_")
    {
        return SocialSubGroup::StatusOrStorySave;
    }

    if is_repeated_forward {
        return SocialSubGroup::RepeatedForward;
    }

    if is_poster_or_flyer {
        return SocialSubGroup::PosterOrFlyer;
    }

    if segments
        .iter()
        .any(|s| matches!(s.as_str(), "private" | "received" | "whatsapp images" | "telegram images"))
        || stem_lower.starts_with("received_")
        || (app == SocialApp::WhatsApp
            && ((stem_lower.starts_with("img-") && stem_lower.contains("-wa"))
                || (stem_lower.starts_with("stk-") && stem_lower.contains("-wa"))))
        || app == SocialApp::Telegram
    {
        return SocialSubGroup::Received;
    }

    SocialSubGroup::Other
}

/// Classifies `item` into a [`SocialClassification`] strictly from reliable path, filename, and
/// visual/cluster hints (`REQ-SOC-001`).
///
/// Hard invariant (`REQ-SOC-002`): items with `FolderOrigin::Camera` or optical
/// `CameraExif::has_optical_signature()` ALWAYS return `None`.
pub fn classify_social_with_hints(
    item: &MediaItem,
    is_repeated_forward: bool,
    is_screenshot_item: bool,
    is_poster_or_flyer: bool,
) -> Option<SocialClassification> {
    // REQ-SOC-002: Camera originals and optical-EXIF personal photos NEVER enter Social mode.
    if item.origin == FolderOrigin::Camera
        || item
            .exif
            .as_ref()
            .is_some_and(CameraExif::has_optical_signature)
    {
        return None;
    }

    let parent_segments: Vec<String> = item
        .path
        .parent()
        .into_iter()
        .flat_map(Path::components)
        .filter_map(|c| match c {
            Component::Normal(os_seg) => Some(os_seg.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();

    let stem_lower = item
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    let (app, evidence) = detect_app_from_folders(&parent_segments)
        .or_else(|| detect_app_from_filename(&stem_lower))?;

    let sub_group = detect_sub_group(
        &parent_segments,
        &stem_lower,
        app,
        is_repeated_forward,
        is_screenshot_item,
        is_poster_or_flyer,
    );

    Some(SocialClassification {
        app,
        sub_group,
        is_duplicate_or_forward: is_repeated_forward,
        evidence: evidence.to_owned(),
    })
}

/// Classifies `item` into a [`SocialClassification`] strictly from reliable path, filename, and
/// duplicate-cluster evidence (`REQ-SOC-001`).
///
/// Hard invariant (`REQ-SOC-002`): items with `FolderOrigin::Camera` or optical
/// `CameraExif::has_optical_signature()` ALWAYS return `None`.
pub fn classify_social(
    item: &MediaItem,
    is_repeated_forward: bool,
    is_screenshot_item: bool,
) -> Option<SocialClassification> {
    classify_social_with_hints(item, is_repeated_forward, is_screenshot_item, false)
}

#[test]
fn wave2_telegram_package_precedes_messenger_substring() {
    for (package, app) in [
        ("org.telegram.messenger", SocialApp::Telegram),
        ("com.facebook.orca", SocialApp::Messenger),
        ("messenger", SocialApp::Messenger),
    ] {
        assert_eq!(detect_app_from_folders(&[package.into()]).unwrap().0, app);
    }
}
