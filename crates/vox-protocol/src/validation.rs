use thiserror::Error;

const COMMON_PASSWORDS: &[&str] = &[
    "1234567890",
    "password123",
    "qwerty12345",
    "letmein1234",
    "admin123456",
    "welcome1234",
    "iloveyou123",
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ValidationError {
    #[error("email address is invalid")]
    InvalidEmail,
    #[error("username must be 3 to 20 characters using lowercase letters, digits, '_' or '-'")]
    InvalidUsername,
    #[error("tag must be 1 to 6 alphanumeric characters (A-Z, 0-9)")]
    InvalidUserTag,
    #[error("bio must be 500 characters or fewer")]
    InvalidBio,
    #[error("password must be 10 to 128 characters and not a common password")]
    WeakPassword,
    #[error("verification code must be exactly 6 digits")]
    InvalidVerificationCode,
    #[error("display name must be 1 to 64 characters")]
    InvalidDisplayName,
    #[error("status must be one of: online, idle, dnd, offline")]
    InvalidStatus,
    #[error("community name must be 2 to 64 characters")]
    InvalidCommunityName,
    #[error("channel name must be 1 to 64 characters")]
    InvalidChannelName,
    #[error("channel kind must be 'text' or 'voice'")]
    InvalidChannelKind,
    #[error("role name must be 1 to 48 characters")]
    InvalidRoleName,
    #[error("message content must be 1 to 4000 characters")]
    InvalidMessageContent,
    #[error("reaction emoji must be 1 to 64 characters without whitespace")]
    InvalidEmoji,
    #[error("custom emoji name must be 2 to 32 characters using letters, digits, or '_'")]
    InvalidCustomEmojiName,
    #[error("category name must be 1 to 64 characters")]
    InvalidCategoryName,
    #[error("slowmode must be between 0 and 21600 seconds")]
    InvalidSlowmode,
    #[error("timeout duration must be between 0 and 2419200 seconds")]
    InvalidTimeoutDuration,
    #[error("profile style contains an unsupported option or invalid hex color")]
    InvalidProfileStyle,
}

pub fn normalize_email(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let Some((local, domain)) = trimmed.split_once('@') else {
        return Err(ValidationError::InvalidEmail);
    };
    if local.is_empty()
        || domain.is_empty()
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || trimmed.contains(char::is_whitespace)
        || trimmed.len() > 254
    {
        return Err(ValidationError::InvalidEmail);
    }
    Ok(trimmed)
}

pub fn validate_username(raw: &str) -> Result<String, ValidationError> {
    let normalized = raw.trim().to_ascii_lowercase();
    let len = normalized.len();
    if !(3..=20).contains(&len) {
        return Err(ValidationError::InvalidUsername);
    }
    if !normalized
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    {
        return Err(ValidationError::InvalidUsername);
    }
    Ok(normalized)
}

pub fn validate_user_tag(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim().trim_start_matches('#').to_ascii_uppercase();
    let len = trimmed.len();
    if !(1..=6).contains(&len) || !trimmed.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(ValidationError::InvalidUserTag);
    }
    Ok(trimmed)
}

pub fn validate_bio(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > 500 {
        return Err(ValidationError::InvalidBio);
    }
    Ok(trimmed.to_string())
}

pub fn validate_password(password: &str) -> Result<(), ValidationError> {
    let len = password.chars().count();
    if !(10..=128).contains(&len) {
        return Err(ValidationError::WeakPassword);
    }
    let lower = password.to_ascii_lowercase();
    if COMMON_PASSWORDS.contains(&lower.as_str()) {
        return Err(ValidationError::WeakPassword);
    }
    Ok(())
}

pub fn validate_verification_code(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ValidationError::InvalidVerificationCode);
    }
    Ok(trimmed.to_string())
}

pub fn validate_display_name(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=64).contains(&len) {
        return Err(ValidationError::InvalidDisplayName);
    }
    Ok(trimmed.to_string())
}

pub fn validate_status(raw: &str) -> Result<String, ValidationError> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "online" | "idle" | "dnd" | "offline" => Ok(normalized),
        _ => Err(ValidationError::InvalidStatus),
    }
}

pub fn validate_community_name(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(2..=64).contains(&len) {
        return Err(ValidationError::InvalidCommunityName);
    }
    Ok(trimmed.to_string())
}

pub fn validate_channel_kind(raw: &str) -> Result<String, ValidationError> {
    let normalized = raw.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "text" | "voice" => Ok(normalized),
        _ => Err(ValidationError::InvalidChannelKind),
    }
}

pub fn validate_channel_name(raw: &str, kind: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=64).contains(&len) {
        return Err(ValidationError::InvalidChannelName);
    }
    if kind == "text" {
        let slug: String = trimmed
            .to_ascii_lowercase()
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let cleaned = slug.trim_matches('-').to_string();
        if cleaned.is_empty() {
            return Err(ValidationError::InvalidChannelName);
        }
        Ok(cleaned)
    } else {
        Ok(trimmed.to_string())
    }
}

pub fn validate_role_name(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=48).contains(&len) {
        return Err(ValidationError::InvalidRoleName);
    }
    Ok(trimmed.to_string())
}

pub fn validate_message_content(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=4000).contains(&len) {
        return Err(ValidationError::InvalidMessageContent);
    }
    Ok(trimmed.to_string())
}

pub fn validate_emoji(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=64).contains(&len) || trimmed.chars().any(char::is_whitespace) {
        return Err(ValidationError::InvalidEmoji);
    }
    Ok(trimmed.to_string())
}

pub fn validate_custom_emoji_name(raw: &str) -> Result<String, ValidationError> {
    let normalized = raw.trim().trim_matches(':').to_ascii_lowercase();
    let len = normalized.len();
    if !(2..=32).contains(&len)
        || !normalized
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    {
        return Err(ValidationError::InvalidCustomEmojiName);
    }
    Ok(normalized)
}

pub fn validate_category_name(raw: &str) -> Result<String, ValidationError> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if !(1..=64).contains(&len) {
        return Err(ValidationError::InvalidCategoryName);
    }
    Ok(trimmed.to_string())
}

pub fn validate_slowmode_seconds(seconds: i32) -> Result<i32, ValidationError> {
    if !(0..=21_600).contains(&seconds) {
        return Err(ValidationError::InvalidSlowmode);
    }
    Ok(seconds)
}

pub fn validate_timeout_seconds(seconds: i64) -> Result<i64, ValidationError> {
    if !(0..=2_419_200).contains(&seconds) {
        return Err(ValidationError::InvalidTimeoutDuration);
    }
    Ok(seconds)
}

pub fn validate_profile_style(
    style: &crate::auth::ProfileStyleDto,
) -> Result<crate::auth::ProfileStyleDto, ValidationError> {
    let font = match style.font.as_deref() {
        Some(f) if matches!(f, "default" | "serif" | "mono" | "display" | "rounded") => {
            Some(f.to_string())
        }
        Some(_) => return Err(ValidationError::InvalidProfileStyle),
        None => None,
    };

    let border_style = match style.border_style.as_deref() {
        Some(b) if matches!(b, "default" | "accent" | "glow" | "gradient" | "double") => {
            Some(b.to_string())
        }
        Some(_) => return Err(ValidationError::InvalidProfileStyle),
        None => None,
    };

    let border_color = match style.border_color.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(hex)
            if hex.len() == 7
                && hex.starts_with('#')
                && hex[1..].bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            Some(hex.to_ascii_lowercase())
        }
        Some(_) => return Err(ValidationError::InvalidProfileStyle),
    };

    let overlay = match style.overlay.as_deref() {
        Some(o)
            if matches!(
                o,
                "none" | "midnight" | "aurora" | "sunset" | "forest" | "glass"
            ) =>
        {
            Some(o.to_string())
        }
        Some(_) => return Err(ValidationError::InvalidProfileStyle),
        None => None,
    };

    let animation = match style.animation.as_deref() {
        Some(a)
            if matches!(
                a,
                "none" | "shimmer" | "float_glow" | "pulse_border" | "prism"
            ) =>
        {
            Some(a.to_string())
        }
        Some(_) => return Err(ValidationError::InvalidProfileStyle),
        None => None,
    };

    Ok(crate::auth::ProfileStyleDto {
        font,
        border_style,
        border_color,
        overlay,
        animation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_email() {
        assert_eq!(
            normalize_email("  Alice@Example.COM "),
            Ok(String::from("alice@example.com"))
        );
        assert_eq!(
            normalize_email("not-an-email"),
            Err(ValidationError::InvalidEmail)
        );
        assert_eq!(
            normalize_email("a@.com"),
            Err(ValidationError::InvalidEmail)
        );
    }

    #[test]
    fn validates_username_password_and_code() {
        assert_eq!(validate_username("Alex_01"), Ok(String::from("alex_01")));
        assert_eq!(
            validate_username("ab"),
            Err(ValidationError::InvalidUsername)
        );
        assert_eq!(
            validate_password("password123"),
            Err(ValidationError::WeakPassword)
        );
        assert_eq!(validate_password("correct-horse-battery-staple"), Ok(()));
        assert_eq!(
            validate_verification_code(" 042918 "),
            Ok(String::from("042918"))
        );
        assert_eq!(
            validate_verification_code("12ab56"),
            Err(ValidationError::InvalidVerificationCode)
        );
        assert_eq!(validate_user_tag("#a7f2"), Ok(String::from("A7F2")));
        assert_eq!(validate_user_tag("VOX999"), Ok(String::from("VOX999")));
        assert_eq!(
            validate_user_tag("TOO_LONG"),
            Err(ValidationError::InvalidUserTag)
        );
        assert_eq!(
            validate_username("this_username_is_way_too_long"),
            Err(ValidationError::InvalidUsername)
        );
        assert!(validate_bio("Hello from Vekko!").is_ok());
        assert_eq!(
            validate_custom_emoji_name(":Party_Parrot:"),
            Ok(String::from("party_parrot"))
        );
        assert_eq!(
            validate_custom_emoji_name("a"),
            Err(ValidationError::InvalidCustomEmojiName)
        );
        assert_eq!(
            validate_custom_emoji_name("bad-name!"),
            Err(ValidationError::InvalidCustomEmojiName)
        );
    }

    #[test]
    fn validates_category_slowmode_and_timeout() {
        assert_eq!(
            validate_category_name("  General  "),
            Ok(String::from("General"))
        );
        assert_eq!(
            validate_category_name("   "),
            Err(ValidationError::InvalidCategoryName)
        );
        assert_eq!(validate_slowmode_seconds(0), Ok(0));
        assert_eq!(validate_slowmode_seconds(21_600), Ok(21_600));
        assert_eq!(
            validate_slowmode_seconds(-1),
            Err(ValidationError::InvalidSlowmode)
        );
        assert_eq!(
            validate_slowmode_seconds(21_601),
            Err(ValidationError::InvalidSlowmode)
        );
        assert_eq!(validate_timeout_seconds(600), Ok(600));
        assert_eq!(
            validate_timeout_seconds(-5),
            Err(ValidationError::InvalidTimeoutDuration)
        );
        assert_eq!(
            validate_timeout_seconds(2_500_000),
            Err(ValidationError::InvalidTimeoutDuration)
        );
    }
}
