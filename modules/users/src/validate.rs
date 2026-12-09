//! Input validation for the user form. Pure functions, unit tested.

use qr_core::Role;

pub const MIN_PASSWORD: usize = 8;
pub const MAX_PASSWORD_BYTES: usize = 1024;
pub const MAX_USERNAME: usize = 64;
pub const MAX_EMAIL: usize = 254;

/// Trimmed username: 1..=64 chars of letters/digits/`.`/`_`/`-`. `@` is
/// forbidden so a username can never shadow somebody's email address (both
/// are accepted as login identifiers).
pub fn username(raw: &str) -> Result<String, String> {
    let u = raw.trim();
    if u.is_empty() {
        return Err("Username is required".into());
    }
    if u.chars().count() > MAX_USERNAME {
        return Err(format!(
            "Username must be at most {MAX_USERNAME} characters"
        ));
    }
    if u.contains('@') {
        return Err("Username must not contain '@' (use the email field for that)".into());
    }
    if !u
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err("Username may only contain letters, digits, '.', '_' and '-'".into());
    }
    Ok(u.to_owned())
}

/// Optional email: blank -> None. Otherwise `local@domain.tld`, no
/// whitespace/control characters, at most 254 chars.
pub fn email(raw: &str) -> Result<Option<String>, String> {
    let e = raw.trim();
    if e.is_empty() {
        return Ok(None);
    }
    let bad = || Err("Email address is not valid".to_owned());
    if e.len() > MAX_EMAIL || e.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return bad();
    }
    let Some((local, domain)) = e.split_once('@') else {
        return bad();
    };
    if local.is_empty()
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.contains("..")
    {
        return bad();
    }
    Ok(Some(e.to_owned()))
}

/// A new password (add, or edit with a non-blank value).
pub fn password(raw: &str) -> Result<(), String> {
    if raw.chars().count() < MIN_PASSWORD {
        return Err(format!(
            "Password must be at least {MIN_PASSWORD} characters"
        ));
    }
    if raw.len() > MAX_PASSWORD_BYTES {
        return Err("Password is too long".into());
    }
    Ok(())
}

pub fn role(raw: &str) -> Result<Role, String> {
    match raw.trim() {
        "super" => Ok(Role::Super),
        "admin" => Ok(Role::Admin),
        "member" => Ok(Role::Member),
        _ => Err("Please choose a role".into()),
    }
}

pub fn role_value(r: Role) -> &'static str {
    match r {
        Role::Super => "super",
        Role::Admin => "admin",
        Role::Member => "member",
    }
}

pub fn role_label(r: Role) -> &'static str {
    match r {
        Role::Super => "Super admin",
        Role::Admin => "Admin",
        Role::Member => "Member",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usernames() {
        assert_eq!(username("  bob.smith-1 ").unwrap(), "bob.smith-1");
        assert!(username("").is_err());
        assert!(username("   ").is_err());
        assert!(username("a@b.com").is_err());
        assert!(username("has space").is_err());
        assert!(username("<script>").is_err());
        assert!(username(&"a".repeat(65)).is_err());
        assert!(username(&"a".repeat(64)).is_ok());
    }

    #[test]
    fn emails() {
        assert_eq!(email("  ").unwrap(), None);
        assert_eq!(email("a@b.co").unwrap().as_deref(), Some("a@b.co"));
        for bad in [
            "a", "a@b", "@b.co", "a@@b.co", "a b@c.co", "a@b..co", "a@.co", "a@b.",
        ] {
            assert!(email(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn passwords_and_roles() {
        assert!(password("1234567").is_err());
        assert!(password("12345678").is_ok());
        assert!(password(&"x".repeat(2000)).is_err());
        assert_eq!(role("member").unwrap(), Role::Member);
        assert!(role("user").is_err());
        assert!(role("").is_err());
    }
}
