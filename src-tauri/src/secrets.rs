//! Keys kept in the Mac's Keychain, never in the app's database.

#[cfg(all(not(test), target_os = "macos"))]
mod place {
    use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

    const SERVICE: &str = "Aeris Bot";
    /// The Keychain's own code for "there is no such item".
    const NOT_FOUND: i32 = -25300;

    fn explain(error: security_framework::base::Error) -> String {
        format!("The Mac's Keychain did not allow it: {error}")
    }

    pub fn save(name: &str, value: &str) -> Result<(), String> {
        set_generic_password(SERVICE, name, value.as_bytes()).map_err(explain)
    }

    pub fn load(name: &str) -> Result<Option<String>, String> {
        match get_generic_password(SERVICE, name) {
            Ok(value) => String::from_utf8(value).map(Some).map_err(|error| error.to_string()),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(explain(error)),
        }
    }

    pub fn delete(name: &str) -> Result<(), String> {
        match delete_generic_password(SERVICE, name) {
            Err(error) if error.code() != NOT_FOUND => Err(explain(error)),
            _ => Ok(()),
        }
    }
}

#[cfg(all(not(test), not(target_os = "macos")))]
mod place {
    const ONLY_MAC: &str = "Keys can only be kept on a Mac for now.";

    pub fn save(_: &str, _: &str) -> Result<(), String> {
        Err(ONLY_MAC.into())
    }

    pub fn load(_: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    pub fn delete(_: &str) -> Result<(), String> {
        Ok(())
    }
}

pub use place::{delete, load, save};

#[cfg(test)]
mod place {
    //! Tests keep keys in memory and leave the real Keychain alone.
    use std::{collections::HashMap, sync::Mutex};

    static KEPT: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

    pub fn save(name: &str, value: &str) -> Result<(), String> {
        KEPT.lock().unwrap().get_or_insert_default().insert(name.into(), value.into());
        Ok(())
    }

    pub fn load(name: &str) -> Result<Option<String>, String> {
        Ok(KEPT.lock().unwrap().get_or_insert_default().get(name).cloned())
    }

    pub fn delete(name: &str) -> Result<(), String> {
        KEPT.lock().unwrap().get_or_insert_default().remove(name);
        Ok(())
    }
}
