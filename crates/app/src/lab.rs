//! This target cannot be used with the production bundle or its access group.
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
    if permitted(ENABLED, bundle, group) {
        Ok(())
    } else {
        Err(crate::model::WalletError::Configuration)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
