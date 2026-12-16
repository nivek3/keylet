//! The local preview shares signing entitlements but keeps lab services and catalogs.
pub(crate) const ID: &str = "com.nivek3.keylet.signerlab";
pub(crate) const ENABLED: bool = cfg!(feature = "signer-lab");

fn permitted(lab: bool, bundle: &str, group: &str) -> bool {
    if !lab {
        return bundle != ID;
    }
    bundle == ID
        && group.split_once('.').is_some_and(|(prefix, id)| {
            id == ID && !prefix.is_empty() && prefix.bytes().all(|c| c.is_ascii_alphanumeric())
        })
}

pub(crate) fn validate(bundle: &str, group: &str) -> crate::model::Result<()> {
    let allowed = if cfg!(feature = "signer-lab-local") {
        bundle == "com.nivek3.keylet" && group == "B4Y5S68RM3.com.nivek3.keylet"
    } else {
        permitted(ENABLED, bundle, group)
    };
    if allowed {
        Ok(())
    } else {
        Err(crate::model::WalletError::Configuration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_identity_requires_local_preview_and_exact_group() {
        let id = "com.nivek3.keylet";
        let group = "B4Y5S68RM3.com.nivek3.keylet";
        assert_eq!(
            validate(id, group).is_ok(),
            !ENABLED || cfg!(feature = "signer-lab-local")
        );
        if cfg!(feature = "signer-lab-local") {
            assert!(validate(id, "OTHER.com.nivek3.keylet").is_err());
            assert!(validate(ID, group).is_err());
        }
    }

    #[test]
    fn export_build_is_bound_to_a_separate_group_bundle() {
        let group = format!("TEAM.{ID}");
        assert!(permitted(true, ID, &group));
        assert!(!permitted(false, ID, &group));

        assert!(!permitted(true, "com.nivek3.keylet", &group));
        assert!(!permitted(true, ID, "TEAM.com.nivek3.keylet"));
        assert!(!permitted(true, ID, "*.com.nivek3.keylet.signerlab"));
    }
}
