mod signers;
use crate::model::{
    KeyRequest, MAX_SECRET_BYTES, Result, SavedAccount, SignerSummary, StoredWallet, WalletError,
    WalletSeed, WalletSummary,
};
use core_foundation::{
    array::CFArray,
    base::{CFType, TCFType},
    boolean::CFBoolean,
    data::CFData,
    dictionary::CFDictionary,
    number::CFNumber,
    string::{CFString, CFStringRef},
};
use objc2::{MainThreadMarker, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSColor, NSEvent, NSEventMask,
    NSEventModifierFlags, NSEventType, NSPasteboard, NSTextInputContext,
};
use objc2_foundation::{NSBundle, NSString};
use objc2_local_authentication::LAContext;
use security_framework_sys::{
    access_control::{
        SecAccessControlCreateWithFlags, kSecAccessControlUserPresence,
        kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    },
    code_signing::{SecCodeCheckValidity, SecCodeCopySelf, SecCodeRef, SecStaticCodeRef},
    item::{
        kSecAttrAccessControl, kSecAttrAccessGroup, kSecAttrAccount, kSecAttrLabel,
        kSecAttrService, kSecAttrSynchronizable, kSecClass, kSecClassGenericPassword,
        kSecMatchLimit, kSecMatchLimitAll, kSecReturnAttributes, kSecReturnData,
        kSecReturnPersistentRef, kSecUseAuthenticationContext, kSecUseDataProtectionKeychain,
        kSecValueData,
    },
    keychain_item::{SecItemAdd, SecItemCopyMatching, SecItemDelete, SecItemUpdate},
    random::{SecRandomCopyBytes, kSecRandomDefault},
};
pub(crate) use signers::{CheckedSigner, LegacySigner, confirm, require_graphics};
use std::{
    cell::{Cell, RefCell},
    ptr::{self, NonNull},
    rc::Rc,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SETTINGS_SERVICE: &str = if crate::lab::ENABLED {
    "local.keylet.signerlab.settings.v1"
} else {
    "local.keylet.settings.v1"
};
const WALLET_SERVICE: &str = if crate::lab::ENABLED {
    "local.keylet.signerlab.mnemonic.v1"
} else {
    "local.keylet.mnemonic.v1"
};
const SIGNER_SERVICE: &str = if crate::lab::ENABLED {
    "local.keylet.signerlab.signer.v1"
} else {
    "local.keylet.signer.v1"
};
const NODE_TTL_ACCOUNT: &str = "node-authentication-ttl";
const SIGNER_TTL_ACCOUNT: &str = "signer-authentication-ttl";
const ITEM_NOT_FOUND: i32 = -25300;
const DUPLICATE_ITEM: i32 = -25299;

type Dict = CFDictionary<CFString, CFType>;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecCodeCopyStaticCode(code: SecCodeRef, flags: u32, output: *mut SecStaticCodeRef) -> i32;
    fn SecCodeCopySigningInformation(
        code: SecStaticCodeRef,
        flags: u32,
        output: *mut core_foundation::dictionary::CFDictionaryRef,
    ) -> i32;
    static kSecCodeInfoEntitlementsDict: CFStringRef;
    static kSecCodeInfoFlags: CFStringRef;
    static kSecAttrGeneric: CFStringRef;
    static kSecAttrAccessible: CFStringRef;
    static kSecMatchLimitOne: CFStringRef;
    static kSecValuePersistentRef: CFStringRef;
}
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
    fn EnableSecureEventInput() -> i32;
    fn DisableSecureEventInput() -> i32;
}

// SAFETY: Security exports these functions for the lifetime of the process.
fn status(code: i32) -> Result<()> {
    match code {
        0 => Ok(()),
        -128 => Err(WalletError::Cancelled),
        -25293 | -25308 => Err(WalletError::Authentication),
        ITEM_NOT_FOUND => Err(WalletError::Missing),
        DUPLICATE_ITEM => Err(WalletError::Duplicate),
        -34018 => Err(WalletError::Configuration),
        _ => Err(WalletError::Keychain),
    }
}

/// Wraps one of Security's `CFString` key constants.
///
/// # Safety
///
/// `key` must be a valid `CFStringRef`, such as a process-lifetime Security constant.
unsafe fn symbol(key: CFStringRef) -> CFString {
    // SAFETY: the caller passes a valid CFString; the get rule retains it, so the wrapper owns its own reference.
    unsafe { CFString::wrap_under_get_rule(key) }
}

fn value(dict: &Dict, key: &str) -> Option<CFType> {
    dict.find(CFString::new(key)).map(|v| (*v).clone())
}

fn dictionary(value: &CFType) -> Result<Dict> {
    let untyped = value
        .downcast::<CFDictionary>()
        .ok_or(WalletError::Configuration)?;
    // SAFETY: `untyped` is a live CFDictionary; the get rule retains it for the typed wrapper.
    Ok(unsafe { Dict::wrap_under_get_rule(untyped.as_concrete_TypeRef()) })
}

fn string(value: Option<CFType>) -> Option<String> {
    value?.downcast::<CFString>().map(|s| s.to_string())
}

fn validate_signing(info: &Dict, bundle: &str, group: &str) -> Result<()> {
    if !group.ends_with(&format!(".{bundle}")) || group.contains('*') {
        return Err(WalletError::Configuration);
    }
    // SAFETY: Security exports these keys as process-lifetime CFString constants.
    let ent_key = unsafe { symbol(kSecCodeInfoEntitlementsDict) }.to_string();
    // SAFETY: Security exports these keys as process-lifetime CFString constants.
    let flags_key = unsafe { symbol(kSecCodeInfoFlags) }.to_string();
    let ent = dictionary(&value(info, &ent_key).ok_or(WalletError::Configuration)?)?;
    let flags = value(info, &flags_key)
        .and_then(|v| v.downcast::<CFNumber>())
        .and_then(|n| n.to_i64())
        .ok_or(WalletError::Configuration)?;
    let groups = value(&ent, "keychain-access-groups")
        .and_then(|v| v.downcast::<CFArray>())
        .ok_or(WalletError::Configuration)?;
    let groups: Vec<_> = groups
        .get_all_values()
        .into_iter()
        // SAFETY: the values are borrowed from `groups`, which is alive; the get rule retains each one.
        .map(|v| unsafe { string(Some(CFType::wrap_under_get_rule(v))) })
        .collect();
    if groups != [Some(group.to_owned())]
        || string(value(&ent, "com.apple.application-identifier")).as_deref() != Some(group)
        || flags & 0x10000 == 0
        || flags & 0x2 != 0
    {
        return Err(WalletError::Configuration);
    }
    for key in [
        "com.apple.security.get-task-allow",
        "get-task-allow",
        "com.apple.security.cs.disable-library-validation",
        "com.apple.security.cs.allow-dyld-environment-variables",
        "com.apple.security.cs.allow-unsigned-executable-memory",
    ] {
        if value(&ent, key).is_some_and(|v| v == CFBoolean::true_value().as_CFType()) {
            return Err(WalletError::Configuration);
        }
    }
    Ok(())
}

pub struct AuthContext(Retained<LAContext>);
impl AuthContext {
    pub fn new(reason: &str, no_interaction: bool) -> Self {
        // SAFETY: the context is new and not yet shared; each setter takes a valid value.
        unsafe {
            let context = LAContext::new();
            context.setTouchIDAuthenticationAllowableReuseDuration(0.0);
            context.setLocalizedReason(&NSString::from_str(reason));
            context.setLocalizedCancelTitle(Some(&NSString::from_str("Cancel")));
            context.setInteractionNotAllowed(no_interaction);
            Self(context)
        }
    }

    pub fn evaluate_owner(
        &self,
        reason: &str,
        reply: impl Fn(bool, bool, isize) + Send + Sync + 'static,
    ) {
        use objc2::runtime::Bool;
        use objc2_foundation::NSError;
        use objc2_local_authentication::LAPolicy;
        let callback = block2::RcBlock::new(move |success: Bool, error: *mut NSError| {
            // SAFETY: LocalAuthentication keeps the optional NSError alive for this call.
            let error = unsafe { error.as_ref() };
            reply(
                success.as_bool(),
                error.is_none(),
                error.map_or(0, NSError::code),
            );
        });
        // SAFETY: the nonempty reason outlives the call. LA copies the Send block.
        unsafe {
            self.0.evaluatePolicy_localizedReason_reply(
                LAPolicy::DeviceOwnerAuthentication,
                &NSString::from_str(reason),
                &callback,
            );
        }
    }

    fn as_cf(&self) -> CFType {
        // SAFETY: `self.0` keeps the LAContext alive, and an Objective-C object is a valid CF object; the get rule retains it.
        unsafe { CFType::wrap_under_get_rule(Retained::as_ptr(&self.0).cast()) }
    }
}

/// Bind the owner check and the later Keychain read to the same foreground window.
/// The callback carries only the authentication outcome, never the wallet.
pub(crate) fn authorize_phrase(
    name: &str,
    reply: impl Fn(Result<()>) + Send + Sync + 'static,
) -> Result<impl Fn(&Vault, &str) -> Result<Option<StoredWallet>> + 'static> {
    let mtm = MainThreadMarker::new().ok_or(WalletError::Configuration)?;
    let app = NSApplication::sharedApplication(mtm);
    let window = app.keyWindow().ok_or(WalletError::Cancelled)?;
    let focused = move || {
        let key = app.keyWindow();
        if app.isHidden()
            || !window.isVisible()
            || window.isMiniaturized()
            || key.as_deref().is_some_and(|other| other != &*window)
        {
            return Err(WalletError::Cancelled);
        }
        Ok(app.isActive() && window.isKeyWindow() && key.is_some())
    };
    if !focused()? {
        return Err(WalletError::Cancelled);
    }
    let reason = format!("show the seed phrase for wallet \"{name}\"");
    let context = AuthContext::new(&reason, false);
    context.evaluate_owner(&reason, move |success, no_error, code| {
        reply(match (success, no_error, code) {
            (true, true, 0) => Ok(()),
            (false, false, -2 | -4 | -9) => Err(WalletError::Cancelled),
            _ => Err(WalletError::Authentication),
        });
    });
    Ok(move |vault: &Vault, name: &str| {
        if !focused()? {
            return Ok(None);
        }
        // SAFETY: this request owns the context and the owner check has completed.
        // The read must not open another prompt after the focus check.
        unsafe { context.0.setInteractionNotAllowed(true) };
        let wallet = vault.read(name, &context)?;
        if !focused()? {
            return Err(WalletError::Cancelled);
        }
        Ok(Some(wallet))
    })
}

impl Drop for AuthContext {
    fn drop(&mut self) {
        // SAFETY: invalidating a context this wrapper owns is always valid; later evaluations fail instead of prompting.
        unsafe {
            self.0.invalidate();
        }
    }
}

// Only the pipe-based Node helper and signer sessions retain this context; UI operations use fresh contexts.
#[derive(Default)]
pub struct AuthenticationSession {
    context: Option<AuthContext>,
    authenticated_at: Option<Instant>,
    authenticated_wall: Option<std::time::SystemTime>,
    ttl: Duration,
}

impl AuthenticationSession {
    pub fn clear(&mut self) {
        self.context = None;
        self.authenticated_at = None;
        self.authenticated_wall = None;
    }

    pub fn expire(&mut self, now: Instant) {
        if self
            .authenticated_at
            .is_some_and(|start| now.duration_since(start) >= self.ttl)
            || self
                .authenticated_wall
                .is_some_and(|start| start.elapsed().map_or(true, |age| age >= self.ttl))
        {
            self.clear();
        }
    }

    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.authenticated_at
            .map(|start| self.ttl.saturating_sub(now.duration_since(start)))
    }

    pub fn context(&mut self, reason: &str, ttl: Duration, now: Instant) -> &AuthContext {
        self.expire(now);
        if self.ttl != ttl {
            self.clear();
            self.ttl = ttl;
        }
        self.context
            .get_or_insert_with(|| AuthContext::new(reason, false))
    }

    pub fn complete(&mut self, success: bool, now: Instant) {
        if success && !self.ttl.is_zero() {
            self.authenticated_at.get_or_insert(now);
            self.authenticated_wall
                .get_or_insert_with(std::time::SystemTime::now);
        } else {
            self.clear();
        }
    }
}

pub struct Vault {
    pub group: String,
}

const MAX_WALLET_RECORD_BYTES: usize = 16 * 1024;
const WALLET_RECORD_VERSION: u32 = 1;

impl Vault {
    #[cfg(test)]
    pub(crate) const UI_TEST_GROUP: &str = "test.keylet.ui";

    pub fn new() -> Result<Self> {
        let bundle = NSBundle::mainBundle();
        let id = bundle
            .bundleIdentifier()
            .ok_or(WalletError::Configuration)?
            .to_string();
        let group = bundle
            .objectForInfoDictionaryKey(&NSString::from_str("WalletAccessGroup"))
            .and_then(|v| v.downcast::<NSString>().ok())
            .ok_or(WalletError::Configuration)?
            .to_string();
        if !std::path::Path::new(&bundle.bundlePath().to_string())
            .join("Contents/embedded.provisionprofile")
            .is_file()
        {
            return Err(WalletError::Configuration);
        }
        // SAFETY: each Copy call writes an owned (+1) reference only on success; null is checked, and each result is wrapped under the create rule so it is released exactly once.
        unsafe {
            let mut code = ptr::null_mut();
            if SecCodeCopySelf(0, &raw mut code) != 0 || code.is_null() {
                return Err(WalletError::Configuration);
            }
            let _code = CFType::wrap_under_create_rule(code.cast());
            if SecCodeCheckValidity(code, 0, ptr::null_mut()) != 0 {
                return Err(WalletError::Configuration);
            }
            let mut static_code = ptr::null_mut();
            if SecCodeCopyStaticCode(code, 0, &raw mut static_code) != 0 || static_code.is_null() {
                return Err(WalletError::Configuration);
            }
            let _static = CFType::wrap_under_create_rule(static_code.cast());
            let mut info = ptr::null();
            if SecCodeCopySigningInformation(static_code, 1 << 1, &raw mut info) != 0
                || info.is_null()
            {
                return Err(WalletError::Configuration);
            }
            let info = Dict::wrap_under_create_rule(info);
            validate_signing(&info, &id, &group)?;
            crate::lab::validate(&id, &group)?;
        }
        Ok(Self { group })
    }

    fn query(&self, name: Option<&str>) -> Vec<(CFString, CFType)> {
        self.item_query(WALLET_SERVICE, name)
    }

    fn item_query(&self, service: &str, name: Option<&str>) -> Vec<(CFString, CFType)> {
        // SAFETY: Security exports these CFString constants for the lifetime of the process.
        unsafe {
            let mut pairs = vec![
                (
                    symbol(kSecClass),
                    symbol(kSecClassGenericPassword).as_CFType(),
                ),
                (
                    symbol(kSecUseDataProtectionKeychain),
                    CFBoolean::true_value().as_CFType(),
                ),
                (
                    symbol(kSecAttrAccessGroup),
                    CFString::new(&self.group).as_CFType(),
                ),
                (symbol(kSecAttrService), CFString::new(service).as_CFType()),
                (
                    symbol(kSecAttrSynchronizable),
                    CFBoolean::false_value().as_CFType(),
                ),
            ];
            if let Some(name) = name {
                pairs.push((symbol(kSecAttrAccount), CFString::new(name).as_CFType()));
            }
            pairs
        }
    }

    pub fn authentication_ttl(&self) -> Result<u64> {
        self.read_ttl(NODE_TTL_ACCOUNT)
    }

    pub fn set_authentication_ttl(&self, seconds: u64) -> Result<()> {
        self.write_ttl(NODE_TTL_ACCOUNT, seconds)
    }

    /// How long a signer session may sign without asking again. Defaults to 0.
    pub fn signer_authentication_ttl(&self) -> Result<u64> {
        self.read_ttl(SIGNER_TTL_ACCOUNT)
    }

    pub fn set_signer_authentication_ttl(&self, seconds: u64) -> Result<()> {
        self.write_ttl(SIGNER_TTL_ACCOUNT, seconds)
    }

    fn read_ttl(&self, account: &str) -> Result<u64> {
        #[cfg(test)]
        if self.group == Self::UI_TEST_GROUP {
            return Ok(0); // No saved duration in the synthetic UI fixture.
        }
        // SAFETY: The query owns its attributes. A successful lookup returns a retained object.
        unsafe {
            let mut query = self.item_query(SETTINGS_SERVICE, Some(account));
            query.push((symbol(kSecReturnData), CFBoolean::true_value().as_CFType()));
            query.push((
                symbol(kSecMatchLimit),
                symbol(kSecMatchLimitOne).as_CFType(),
            ));
            let query = Dict::from_CFType_pairs(&query);
            let mut result = ptr::null();
            match SecItemCopyMatching(query.as_concrete_TypeRef(), &raw mut result) {
                ITEM_NOT_FOUND => Ok(0),
                0 if !result.is_null() => {
                    let data = CFType::wrap_under_create_rule(result)
                        .downcast::<CFData>()
                        .ok_or(WalletError::Settings)?;
                    let bytes = data.bytes().try_into().map_err(|_| WalletError::Settings)?;
                    Ok(u64::from_be_bytes(bytes))
                }
                _ => Err(WalletError::Settings),
            }
        }
    }

    fn write_ttl(&self, account: &str, seconds: u64) -> Result<()> {
        let mut query = self.item_query(SETTINGS_SERVICE, Some(account));
        let match_query = Dict::from_CFType_pairs(&query);
        let data = CFData::from_buffer(&seconds.to_be_bytes());
        // SAFETY: The dictionaries retain their values for the duration of each Security call.
        unsafe {
            let data_pair = (symbol(kSecValueData), data.as_CFType());
            let attrs = Dict::from_CFType_pairs(std::slice::from_ref(&data_pair));
            let update = || {
                SecItemUpdate(
                    match_query.as_concrete_TypeRef(),
                    attrs.as_concrete_TypeRef(),
                )
            };
            let result = match update() {
                ITEM_NOT_FOUND => {
                    query.push(data_pair);
                    query.push((
                        symbol(kSecAttrAccessible),
                        symbol(kSecAttrAccessibleWhenUnlockedThisDeviceOnly).as_CFType(),
                    ));
                    let insert = Dict::from_CFType_pairs(&query);
                    match SecItemAdd(insert.as_concrete_TypeRef(), ptr::null_mut()) {
                        DUPLICATE_ITEM => update(),
                        status => status,
                    }
                }
                status => status,
            };
            status(result).map_err(|_| WalletError::Settings)
        }
    }

    fn encode_wallet(wallet: &StoredWallet) -> Result<Zeroizing<Vec<u8>>> {
        let data = Zeroizing::new(serde_json::to_vec(wallet).map_err(|_| WalletError::Corrupt)?);
        if wallet.version != WALLET_RECORD_VERSION || data.len() > MAX_WALLET_RECORD_BYTES {
            return Err(WalletError::Corrupt);
        }
        Ok(data)
    }

    pub fn insert(&self, summary: &WalletSummary, wallet: &StoredWallet) -> Result<()> {
        let name = &summary.name;
        crate::model::validate_name(name)?;
        let data = Self::encode_wallet(wallet)?;
        self.insert_protected(
            WALLET_SERVICE,
            name,
            &format!("Keylet: {name}"),
            &CFData::from_buffer(&data),
            Some(summary.fingerprint()?),
        )
    }

    fn presence_acl() -> Result<CFType> {
        // SAFETY: the returned ACL and optional error are owned and released once.
        unsafe {
            let mut error = ptr::null_mut();
            let acl = SecAccessControlCreateWithFlags(
                ptr::null(),
                kSecAttrAccessibleWhenUnlockedThisDeviceOnly.cast(),
                kSecAccessControlUserPresence,
                &raw mut error,
            );
            let failed = !error.is_null();
            if failed {
                let _ = CFType::wrap_under_create_rule(error.cast());
            }
            if acl.is_null() {
                return Err(WalletError::Configuration);
            }
            let acl = CFType::wrap_under_create_rule(acl.cast());
            if failed {
                return Err(WalletError::Configuration);
            }
            Ok(acl)
        }
    }

    fn insert_protected(
        &self,
        service: &str,
        name: &str,
        label: &str,
        data: &CFData,
        fingerprint: Option<[u8; 32]>,
    ) -> Result<()> {
        // SAFETY: the query and access-control wrappers outlive SecItemAdd; created objects are wrapped under the create rule and released once.
        unsafe {
            let acl = Self::presence_acl()?;
            let mut q = self.item_query(service, Some(name));
            q.push((symbol(kSecAttrAccessControl), acl));
            if let Some(bytes) = fingerprint {
                q.push((
                    symbol(kSecAttrGeneric),
                    CFData::from_buffer(&bytes).as_CFType(),
                ));
            }
            q.push((symbol(kSecAttrLabel), CFString::new(label).as_CFType()));
            q.push((symbol(kSecValueData), data.as_CFType()));
            // Never update duplicates or fall back to the file-based Keychain.
            status(SecItemAdd(
                Dict::from_CFType_pairs(&q).as_concrete_TypeRef(),
                ptr::null_mut(),
            ))
        }
    }

    fn wallet_data_query(
        &self,
        name: &str,
        context: &AuthContext,
    ) -> Result<Vec<(CFString, CFType)>> {
        self.protected_data_query(WALLET_SERVICE, name, context)
    }

    fn protected_data_query(
        &self,
        service: &str,
        name: &str,
        context: &AuthContext,
    ) -> Result<Vec<(CFString, CFType)>> {
        crate::model::validate_name(name)?;
        let mut q = self.item_query(service, Some(name));
        // SAFETY: Security exports these CFString constants for the lifetime of the process.
        unsafe {
            q.push((symbol(kSecUseAuthenticationContext), context.as_cf()));
            q.push((symbol(kSecReturnData), CFBoolean::true_value().as_CFType()));
            q.push((
                symbol(kSecMatchLimit),
                symbol(kSecMatchLimitOne).as_CFType(),
            ));
        }
        Ok(q)
    }

    fn copy_item(q: &[(CFString, CFType)]) -> Result<CFType> {
        // SAFETY: The query owns its attributes. A successful lookup returns a retained object.
        unsafe {
            let mut result = ptr::null();
            status(SecItemCopyMatching(
                Dict::from_CFType_pairs(q).as_concrete_TypeRef(),
                &raw mut result,
            ))?;
            if result.is_null() {
                return Err(WalletError::Corrupt);
            }
            Ok(CFType::wrap_under_create_rule(result))
        }
    }

    fn decode_wallet(data: &CFType) -> Result<StoredWallet> {
        let data = data.downcast::<CFData>().ok_or(WalletError::Corrupt)?;
        if usize::try_from(data.len()).map_err(|_| WalletError::Corrupt)? > MAX_WALLET_RECORD_BYTES
        {
            return Err(WalletError::Corrupt);
        }
        let owned = Zeroizing::new(data.bytes().to_vec());
        let wallet: StoredWallet =
            serde_json::from_slice(&owned).map_err(|_| WalletError::Corrupt)?;
        if wallet.version != WALLET_RECORD_VERSION {
            return Err(WalletError::Corrupt);
        }
        Ok(wallet)
    }

    pub fn read(&self, name: &str, context: &AuthContext) -> Result<StoredWallet> {
        let q = self.wallet_data_query(name, context)?;
        Self::decode_wallet(&Self::copy_item(&q)?)
    }

    /// Match the public catalog to metadata on the current wallet item without unlocking its seed.
    pub fn verified_address(&self, request: &KeyRequest, cached: &WalletSummary) -> Option<String> {
        let context = AuthContext::new("verify a cached wallet address", true);
        let mut query = self.query(Some(&request.name));
        // SAFETY: Security exports these constants for the lifetime of the process.
        unsafe {
            query.push((
                symbol(kSecReturnAttributes),
                CFBoolean::true_value().as_CFType(),
            ));
            query.push((symbol(kSecUseAuthenticationContext), context.as_cf()));
            let attributes = dictionary(&Self::copy_item(&query).ok()?).ok()?;
            let stored = attributes
                .find(symbol(kSecAttrGeneric))?
                .downcast::<CFData>()?;
            cached
                .verified_address(request, stored.bytes())
                .map(str::to_owned)
        }
    }

    /// Derive from the authenticated seed and bind the rebuilt catalog to that exact Keychain item.
    pub fn refresh_address(
        &self,
        request: &KeyRequest,
        remembered: &[SavedAccount],
        context: &AuthContext,
    ) -> Result<(String, WalletSummary)> {
        let mut query = self.wallet_data_query(&request.name, context)?;
        // SAFETY: Security exports these constants for the lifetime of the process.
        unsafe {
            query.push((
                symbol(kSecReturnPersistentRef),
                CFBoolean::true_value().as_CFType(),
            ));
        }
        let item = dictionary(&Self::copy_item(&query)?).map_err(|_| WalletError::Corrupt)?;
        // SAFETY: the item dictionary owns the returned value.
        let data = item
            .find(unsafe { symbol(kSecValueData) })
            .ok_or(WalletError::Corrupt)?;
        let wallet = Self::decode_wallet(&data)?;
        let (address, summary) = WalletSeed::new(&wallet)?.refresh_address(request, remembered)?;
        let target = Self::persistent_item_query(&item, context)?;
        let digest = CFData::from_buffer(&summary.fingerprint()?);
        // SAFETY: both dictionaries retain their values for the duration of SecItemUpdate.
        unsafe {
            let attributes =
                Dict::from_CFType_pairs(&[(symbol(kSecAttrGeneric), digest.as_CFType())]);
            status(SecItemUpdate(
                target.as_concrete_TypeRef(),
                attributes.as_concrete_TypeRef(),
            ))
        }?;
        Ok((address, summary))
    }

    #[cfg(test)]
    fn names_query(&self, context: &AuthContext) -> Dict {
        self.service_names_query(WALLET_SERVICE, context)
    }

    fn service_names_query(&self, service: &str, context: &AuthContext) -> Dict {
        // SAFETY: Security exports these keys as process-lifetime CFString constants.
        unsafe {
            let mut q = self.item_query(service, None);
            q.push((symbol(kSecUseAuthenticationContext), context.as_cf()));
            q.push((
                symbol(kSecReturnAttributes),
                CFBoolean::true_value().as_CFType(),
            ));
            q.push((
                symbol(kSecMatchLimit),
                symbol(kSecMatchLimitAll).as_CFType(),
            ));
            Dict::from_CFType_pairs(&q)
        }
    }

    fn names_with_context(&self, service: &str, context: &AuthContext) -> Result<Vec<String>> {
        // SAFETY: the query outlives SecItemCopyMatching; a non-null result is an owned reference wrapped under the create rule, and rows are borrowed from it while it is alive.
        unsafe {
            let q = self.service_names_query(service, context);
            let mut output = ptr::null();
            let code = SecItemCopyMatching(q.as_concrete_TypeRef(), &raw mut output);
            if code == ITEM_NOT_FOUND {
                return Ok(Vec::new());
            }
            status(code)?;
            if output.is_null() {
                return Err(WalletError::Corrupt);
            }
            let rows = CFType::wrap_under_create_rule(output)
                .downcast::<CFArray>()
                .ok_or(WalletError::Corrupt)?;
            let mut names = Vec::new();
            for row in rows.get_all_values() {
                let row = dictionary(&CFType::wrap_under_get_rule(row))
                    .map_err(|_| WalletError::Corrupt)?;
                if let Some(name) = string(value(&row, &symbol(kSecAttrAccount).to_string())) {
                    names.push(name);
                } else if service == SIGNER_SERVICE {
                    return Err(WalletError::Keychain);
                }
            }
            names.sort();
            if service == SIGNER_SERVICE && names.windows(2).any(|w| w[0] == w[1]) {
                return Err(WalletError::CatalogChanged);
            }
            Ok(names)
        }
    }

    /// Rebuilds every wallet's display cache from Keychain. Addresses remembered in
    /// `previous` are re-derived from each wallet rather than carried over.
    pub fn summaries(&self, previous: &[WalletSummary]) -> Result<Vec<WalletSummary>> {
        let context = AuthContext::new(
            "refresh your wallet list and default account addresses",
            false,
        );
        self.names_with_context(WALLET_SERVICE, &context)?
            .into_iter()
            .map(|name| {
                let wallet = self.read(&name, &context)?;
                WalletSummary::refresh(&name, &wallet, previous)
            })
            .collect()
    }

    fn persistent_reference(item: &Dict) -> Result<CFData> {
        // SAFETY: Security exports this constant for the lifetime of the process.
        item.find(unsafe { symbol(kSecValuePersistentRef) })
            .and_then(|v| v.downcast::<CFData>())
            .filter(|data| !data.is_empty())
            .ok_or(WalletError::Corrupt)
    }

    fn persistent_item_query(item: &Dict, context: &AuthContext) -> Result<Dict> {
        Ok(Self::reference_query(
            &Self::persistent_reference(item)?,
            context,
        ))
    }

    fn reference_query(reference: &CFData, context: &AuthContext) -> Dict {
        // SAFETY: these constants live for the process and the dictionary retains its values.
        unsafe {
            Dict::from_CFType_pairs(&[
                (symbol(kSecValuePersistentRef), reference.as_CFType()),
                (
                    symbol(kSecUseDataProtectionKeychain),
                    CFBoolean::true_value().as_CFType(),
                ),
                (symbol(kSecUseAuthenticationContext), context.as_cf()),
            ])
        }
    }

    pub fn delete_authenticated(&self, name: &str) -> Result<()> {
        let context = AuthContext::new(&format!("permanently delete wallet \"{name}\""), false);
        self.delete_protected(WALLET_SERVICE, name, &context, |data| {
            Self::decode_wallet(data).map(drop)
        })
    }

    fn delete_protected(
        &self,
        service: &str,
        name: &str,
        context: &AuthContext,
        validate: impl FnOnce(&CFType) -> Result<()>,
    ) -> Result<()> {
        let mut q = self.protected_data_query(service, name, context)?;
        // SAFETY: The Security keys are process-lifetime constants and both queries own their values.
        unsafe {
            q.push((
                symbol(kSecReturnPersistentRef),
                CFBoolean::true_value().as_CFType(),
            ));
            let deletion = {
                // Fetch protected data and identity in the same authenticated lookup.
                let item = dictionary(&Self::copy_item(&q)?).map_err(|_| WalletError::Corrupt)?;
                let data = item
                    .find(symbol(kSecValueData))
                    .ok_or(WalletError::Corrupt)?;
                validate(&data)?;
                Self::persistent_item_query(&item, context)?
            };
            status(SecItemDelete(deletion.as_concrete_TypeRef()))
        }
    }
}

pub fn configure_window_background([red, green, blue]: [u8; 3]) -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or(WalletError::Configuration)?;
    let window = NSApplication::sharedApplication(mtm)
        .windows()
        .firstObject()
        .ok_or(WalletError::Configuration)?;
    let background = NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(red) / 255.0,
        f64::from(green) / 255.0,
        f64::from(blue) / 255.0,
        1.0,
    );
    // AppKit can expose this background before the resized OpenGL frame is ready.
    window.setOpaque(true);
    window.setBackgroundColor(Some(&background));
    window.setTitlebarAppearsTransparent(true);
    Ok(())
}

pub fn initialize_accessory() -> Result<()> {
    let mtm = MainThreadMarker::new().ok_or(WalletError::Configuration)?;
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    app.finishLaunching();
    Ok(())
}

pub fn generate_mnemonic() -> Result<Zeroizing<String>> {
    let entropy = random_secret::<16>().map_err(|_| WalletError::Derivation)?;
    wallet_crypto::mnemonic_from_entropy(&entropy).map_err(|_| WalletError::Derivation)
}

pub fn random_secret<const N: usize>() -> Result<Zeroizing<[u8; N]>> {
    let mut entropy = Zeroizing::new([0u8; N]);
    // SAFETY: `entropy` is a writable buffer of exactly N bytes.
    if unsafe { SecRandomCopyBytes(kSecRandomDefault, N, entropy.as_mut_ptr().cast()) } != 0 {
        return Err(WalletError::Keychain);
    }
    Ok(entropy)
}

pub struct SecureInput(bool);
impl SecureInput {
    pub fn ready(&self) -> bool {
        // SAFETY: this Carbon getter takes no arguments and returns a Boolean.
        self.0 && unsafe { IsSecureEventInputEnabled() != 0 }
    }

    pub fn new() -> Self {
        Self(false)
    }

    pub fn set(&mut self, enabled: bool) -> Result<()> {
        if self.0 != enabled {
            // SAFETY: these calls take no arguments; `self.0` tracks the state so enable and disable stay balanced.
            if unsafe {
                if enabled {
                    EnableSecureEventInput()
                } else {
                    DisableSecureEventInput()
                }
            } != 0
            {
                return Err(WalletError::Configuration);
            }
            self.0 = enabled;
        }
        Ok(())
    }
}

impl Drop for SecureInput {
    fn drop(&mut self) {
        let _ = self.set(false);
    }
}

/// Cancel the input method's preedit buffer as well as the widget's local text.
pub fn discard_marked_text() {
    if let Some(mtm) = MainThreadMarker::new()
        && let Some(context) = NSTextInputContext::currentInputContext(mtm)
    {
        context.discardMarkedText();
    }
}

struct ClipboardCopy {
    deadline: Instant,
    change_count: isize,
}

pub struct Clipboard {
    board: Retained<NSPasteboard>,
    expiry: Option<ClipboardCopy>,
    #[cfg(test)]
    isolated: bool,
}

#[cfg(test)]
impl Drop for Clipboard {
    fn drop(&mut self) {
        if self.isolated {
            // SAFETY: Only our named disposable test boards are released.
            unsafe {
                let _: () = objc2::msg_send![&*self.board, releaseGlobally];
            }
        }
    }
}

impl Clipboard {
    pub const CAN_COPY_PHRASE: bool = !crate::lab::ENABLED;

    #[cfg(test)]
    pub fn isolated() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "local.keylet.tests.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let mut clipboard =
            Self::with_board(NSPasteboard::pasteboardWithName(&NSString::from_str(&name)));
        clipboard.isolated = true;
        clipboard
    }

    pub fn new() -> Self {
        Self::with_board(NSPasteboard::generalPasteboard())
    }

    fn with_board(board: Retained<NSPasteboard>) -> Self {
        Self {
            board,
            expiry: None,
            #[cfg(test)]
            isolated: false,
        }
    }

    pub fn copy_phrase(&mut self, words: &str) -> Result<()> {
        if !Self::CAN_COPY_PHRASE {
            return Err(WalletError::Configuration);
        }
        self.copy(words)
    }

    pub fn copy(&mut self, value: &str) -> Result<()> {
        self.board.clearContents();
        if !self.board.setString_forType(
            &NSString::from_str(value),
            &NSString::from_str("public.utf8-plain-text"),
        ) {
            return Err(WalletError::Transport);
        }
        self.expiry = Some(ClipboardCopy {
            deadline: Instant::now() + Duration::from_secs(60),
            change_count: self.board.changeCount(),
        });
        Ok(())
    }

    pub fn paste_text_at(&self, revision: isize) -> Result<Zeroizing<String>> {
        if self.board.changeCount() != revision {
            return Err(WalletError::Input);
        }
        let text = self.paste_text()?;
        // Fetching a promised pasteboard type may itself run another provider.
        if self.board.changeCount() != revision {
            return Err(WalletError::Input);
        }
        Ok(text)
    }

    pub fn paste_text(&self) -> Result<Zeroizing<String>> {
        let value = self
            .board
            .stringForType(&NSString::from_str("public.utf8-plain-text"))
            .ok_or(WalletError::Input)?;
        if value.length() > MAX_SECRET_BYTES {
            return Err(WalletError::Input);
        }
        let value = Zeroizing::new(value.to_string());
        if value.len() > MAX_SECRET_BYTES {
            return Err(WalletError::Input);
        }
        Ok(value)
    }

    pub fn tick(&mut self, now: Instant) {
        if let Some(copy) = &self.expiry {
            if now >= copy.deadline {
                self.clear();
            } else if self.board.changeCount() != copy.change_count {
                self.expiry = None;
            }
        }
    }

    pub fn has_copy(&self) -> bool {
        self.expiry
            .as_ref()
            .is_some_and(|copy| self.board.changeCount() == copy.change_count)
    }

    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.expiry
            .as_ref()
            .filter(|copy| self.board.changeCount() == copy.change_count)
            .map(|copy| copy.deadline.saturating_duration_since(now))
    }

    pub fn clear(&mut self) {
        if let Some(copy) = self.expiry.take()
            && self.board.changeCount() == copy.change_count
        {
            self.board.clearContents();
        }
    }
}

#[derive(Default)]
struct PasteBatch {
    presses: usize,
    positions: Vec<(usize, isize)>,
}

// Intercept before winit can read the system clipboard; egui's input hook is too late.
pub struct ClipboardGate {
    board: Retained<NSPasteboard>,
    monitor: Option<Retained<AnyObject>>,
    blocked: Rc<Cell<bool>>,
    pastes: Rc<RefCell<PasteBatch>>,
}

impl ClipboardGate {
    fn unmonitored(board: Retained<NSPasteboard>) -> Self {
        Self {
            board,
            monitor: None,
            blocked: Rc::new(Cell::new(true)),
            pastes: Rc::default(),
        }
    }

    #[cfg(test)]
    pub fn noop(clipboard: &Clipboard) -> Self {
        Self::unmonitored(clipboard.board.clone())
    }

    fn key_handler(&self) -> block2::RcBlock<dyn Fn(NonNull<NSEvent>) -> *mut NSEvent> {
        let blocked = Rc::clone(&self.blocked);
        let pastes = Rc::clone(&self.pastes);
        let board = self.board.clone();
        block2::RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit passes a valid event that lives for the duration of the handler.
            let e = unsafe { event.as_ref() };
            if !blocked.get() {
                return event.as_ptr();
            }
            if e.r#type() == NSEventType::KeyDown
                && e.modifierFlags().contains(NSEventModifierFlags::Command)
            {
                let key = e
                    .charactersIgnoringModifiers()
                    .map_or_else(String::new, |s| s.to_string().to_ascii_lowercase());
                if matches!(key.as_str(), "c" | "x" | "v") {
                    // Forward only the intent. The focused import field reads the pasteboard.
                    if key == "v"
                        && !e.isARepeat()
                        && !e.modifierFlags().intersects(
                            NSEventModifierFlags::Control | NSEventModifierFlags::Option,
                        )
                    {
                        let revision = board.changeCount();
                        let mut batch = pastes.borrow_mut();
                        let position = batch.presses;
                        batch.positions.push((position, revision));
                    }
                    return ptr::null_mut();
                }
            }
            pastes.borrow_mut().presses += 1;
            event.as_ptr()
        })
    }

    pub fn new() -> Result<Self> {
        let mut gate = Self::unmonitored(NSPasteboard::generalPasteboard());
        let block = gate.key_handler();
        // SAFETY: AppKit retains the block; the handler only reads the event and returns it or null.
        let monitor = unsafe {
            NSEvent::addLocalMonitorForEventsMatchingMask_handler(
                NSEventMask::KeyDown | NSEventMask::LeftMouseDown,
                &block,
            )
        }
        .ok_or(WalletError::Configuration)?;
        gate.monitor = Some(monitor);
        Ok(gate)
    }

    pub fn ready(&self) -> bool {
        self.monitor.is_some() && self.blocked.get()
    }

    pub fn set_blocked(&self, blocked: bool) {
        // Drop unhandled shortcuts at the frame boundary, even between blocked pages.
        self.clear_pastes();
        self.blocked.set(blocked);
    }

    pub fn clear_pastes(&self) {
        self.pastes.take();
    }

    // Count from the end of the batch. This keeps each ⌘V in sequence
    // without retaining keys or clipboard text. Bind each intent to its own revision.
    pub fn take_pastes(
        &self,
        observed_presses: usize,
    ) -> impl Iterator<Item = (usize, Option<isize>)> + use<> {
        let batch = self.pastes.take();
        batch
            .positions
            .into_iter()
            .rev()
            .map(move |(position, revision)| {
                // An IME or another handler can consume a key before winit
                // receives it. Never guess which side of a Tab the paste was on.
                if batch.presses > observed_presses {
                    (0, None)
                } else {
                    (batch.presses - position, Some(revision))
                }
            })
    }

    #[cfg(test)]
    pub fn simulate_command_key(&self, key: &str, code: u16) -> bool {
        self.simulate_key(key, code, true)
    }

    #[cfg(test)]
    pub fn simulate_key(&self, key: &str, code: u16, command: bool) -> bool {
        use objc2_foundation::NSPoint;
        let flags = if command {
            NSEventModifierFlags::Command
        } else {
            NSEventModifierFlags::empty()
        };
        let chars = NSString::from_str(key);
        let event = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
            NSEventType::KeyDown, NSPoint::new(0.0, 0.0), flags,
            0.0, 0, None, &chars, &chars, false, code
        ).unwrap();
        self.key_handler().call((NonNull::from(&*event),)).is_null()
    }
}

impl Drop for ClipboardGate {
    fn drop(&mut self) {
        if let Some(monitor) = &self.monitor {
            // SAFETY: `monitor` came from addLocalMonitorForEventsMatchingMask and is removed exactly once.
            unsafe {
                NSEvent::removeMonitor(monitor);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallet_record_limits_apply_to_serialized_bytes() {
        let mut wallet = StoredWallet {
            version: 1,
            mnemonic: String::new(),
            passphrase: String::new(),
        };
        let bytes = |w: &StoredWallet| Zeroizing::new(serde_json::to_vec(w).unwrap());
        let decode =
            |w: &StoredWallet| Vault::decode_wallet(&CFData::from_buffer(&bytes(w)).as_CFType());
        let padding = 16_384 - bytes(&wallet).len();
        wallet.mnemonic = "x".repeat(padding);
        assert_eq!(bytes(&wallet).len(), 16_384);
        let encoded = Vault::encode_wallet(&wallet).unwrap();
        assert_eq!(encoded.len(), 16_384);
        assert!(Vault::decode_wallet(&CFData::from_buffer(&encoded).as_CFType()).is_ok());

        wallet.mnemonic.push('x');
        assert_eq!(bytes(&wallet).len(), 16_385);
        assert!(matches!(decode(&wallet), Err(WalletError::Corrupt)));
        assert!(matches!(
            Vault::encode_wallet(&wallet),
            Err(WalletError::Corrupt)
        ));

        wallet.mnemonic.clear();
        wallet.version = 2;
        assert!(matches!(decode(&wallet), Err(WalletError::Corrupt)));
        assert!(matches!(
            Vault::encode_wallet(&wallet),
            Err(WalletError::Corrupt)
        ));
    }

    #[test]
    fn node_authentication_window_is_fixed_and_zero_never_retains_a_context() {
        let now = Instant::now();
        let mut session = AuthenticationSession::default();
        session.context("Public fixture", Duration::from_secs(300), now);
        assert!(session.authenticated_at.is_none());
        session.complete(true, now);
        session.context(
            "Public fixture",
            Duration::from_secs(300),
            now + Duration::from_secs(299),
        );
        session.complete(true, now + Duration::from_secs(299));
        assert_eq!(
            session.remaining(now + Duration::from_secs(299)),
            Some(Duration::from_secs(1))
        );
        session.expire(now + Duration::from_secs(300));
        assert!(session.context.is_none());
        session.context("Public fixture", Duration::ZERO, now);
        session.complete(true, now);
        assert!(session.context.is_none());
        session.context("Public fixture", Duration::from_secs(300), now);
        session.complete(false, now);
        assert!(session.context.is_none());
        session.context("Public fixture", Duration::from_secs(300), now);
        session.complete(true, now);
        session.context("Public fixture", Duration::ZERO, now);
        assert!(session.authenticated_at.is_none());
        session.context("Public fixture", Duration::from_secs(300), now);
        session.complete(true, now);
        session.authenticated_wall = Some(std::time::SystemTime::now() - Duration::from_secs(301));
        session.expire(now);
        assert!(session.context.is_none());
        session.context("Public fixture", Duration::from_secs(300), now);
        session.complete(true, now);
        session.authenticated_wall = Some(std::time::SystemTime::now() + Duration::from_secs(10));
        session.expire(now);
        assert!(session.context.is_none());
    }

    #[test]
    fn system_entropy_generates_a_valid_twelve_word_wallet_without_persistence() {
        let phrase = generate_mnemonic().unwrap();
        assert_eq!(phrase.split_whitespace().count(), 12);
        let wallet = StoredWallet {
            version: 1,
            mnemonic: phrase.to_string(),
            passphrase: String::new(),
        };
        let request = crate::model::KeyRequest {
            name: "memory-only-test".into(),
            curve: crate::model::Curve::Secp256k1,
            path: "m/44'/60'/0'/0/0".into(),
        };
        assert!(crate::model::derive(&wallet, &request, None).is_ok());
    }

    #[test]
    fn clipboard_gate_tracks_current_page_in_every_build() {
        let clipboard = Clipboard::isolated();
        let gate = ClipboardGate::noop(&clipboard);
        for blocked in [false, true, false] {
            gate.set_blocked(blocked);
            assert_eq!(gate.blocked.get(), blocked);
        }
    }

    #[test]
    fn clipboard_public_and_phrase_copies_follow_build_policy() {
        // Only compare names on the system board. All writes use disposable boards.
        let system = Clipboard::new();
        assert_eq!(
            system.board.name(),
            NSPasteboard::generalPasteboard().name()
        );
        let mut clipboard = Clipboard::isolated();
        clipboard.copy("public field").unwrap();
        assert_eq!(clipboard.paste_text().unwrap().as_str(), "public field");
        let count = clipboard.board.changeCount();
        let result = clipboard.copy_phrase("synthetic phrase fixture");
        if cfg!(feature = "signer-lab") {
            assert_eq!(result, Err(WalletError::Configuration));
            assert_eq!(clipboard.board.changeCount(), count);
            assert_eq!(clipboard.paste_text().unwrap().as_str(), "public field");
        } else {
            result.unwrap();
            assert_eq!(
                clipboard.paste_text().unwrap().as_str(),
                "synthetic phrase fixture"
            );
        }
        assert!(clipboard.has_copy());
        clipboard.tick(Instant::now() + Duration::from_secs(61));
        assert!(clipboard.paste_text().is_err());
        clipboard.copy("public again").unwrap();
        assert_eq!(clipboard.paste_text().unwrap().as_str(), "public again");
        clipboard.clear();
    }

    #[test]
    fn clipboard_expiry_preserves_new_content_and_resets_timer() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let mut clipboard = Clipboard::with_board(board.clone());
        assert!(!clipboard.has_copy());
        board.setString_forType(
            &NSString::from_str("unrelated initial content"),
            &NSString::from_str("public.utf8-plain-text"),
        );
        assert!(!clipboard.has_copy());
        clipboard.copy("public clipboard test sentinel").unwrap();
        assert!(clipboard.has_copy());
        assert_eq!(
            clipboard.paste_text().unwrap().as_str(),
            "public clipboard test sentinel"
        );
        clipboard.tick(Instant::now() + Duration::from_secs(61));
        assert!(clipboard.paste_text().is_err());
        assert!(!clipboard.has_copy());
        clipboard.copy("public clipboard test sentinel").unwrap();
        board.clearContents();
        board.setString_forType(
            &NSString::from_str("new unrelated content"),
            &NSString::from_str("public.utf8-plain-text"),
        );
        clipboard.tick(Instant::now() + Duration::from_secs(61));
        assert_eq!(
            clipboard.paste_text().unwrap().as_str(),
            "new unrelated content"
        );
        clipboard.copy("public test again").unwrap();
        let previous = clipboard.expiry.as_ref().unwrap().deadline;
        clipboard.copy("public test again").unwrap();
        assert!(clipboard.expiry.as_ref().unwrap().deadline >= previous);
        clipboard.clear();
        assert!(!clipboard.has_copy());
        assert!(clipboard.paste_text().is_err());
        clipboard.copy("public manual clear fixture").unwrap();
        board.clearContents();
        board.setString_forType(
            &NSString::from_str("new unrelated content"),
            &NSString::from_str("public.utf8-plain-text"),
        );
        assert!(!clipboard.has_copy());
        clipboard.clear();
        assert_eq!(
            clipboard.paste_text().unwrap().as_str(),
            "new unrelated content"
        );
        // SAFETY: `releaseGlobally` takes no arguments and returns nothing; `board` is a live pasteboard.
        unsafe {
            let _: () = objc2::msg_send![&*board, releaseGlobally];
        }
    }

    #[test]
    fn private_data_protection_query_and_fresh_authentication_context() {
        let vault = Vault {
            group: "PREFIX.com.example.Wallet".into(),
        };
        let query = Dict::from_CFType_pairs(&vault.query(Some("public-test")));
        // SAFETY: Security exports these keys as process-lifetime CFString constants.
        unsafe {
            assert_eq!(
                value(&query, &symbol(kSecUseDataProtectionKeychain).to_string()),
                Some(CFBoolean::true_value().as_CFType())
            );
            assert_eq!(
                value(&query, &symbol(kSecAttrSynchronizable).to_string()),
                Some(CFBoolean::false_value().as_CFType())
            );
            assert_eq!(
                string(value(&query, &symbol(kSecAttrService).to_string())).as_deref(),
                Some(if cfg!(feature = "signer-lab") {
                    "local.keylet.signerlab.mnemonic.v1"
                } else {
                    "local.keylet.mnemonic.v1"
                })
            );
            assert_eq!(
                string(value(&query, &symbol(kSecAttrAccessGroup).to_string())).as_deref(),
                Some(vault.group.as_str())
            );
            let context = AuthContext::new("Public configuration test", true);
            // The reuse duration must be exactly zero, not approximately.
            assert_eq!(
                context
                    .0
                    .touchIDAuthenticationAllowableReuseDuration()
                    .to_bits(),
                0.0_f64.to_bits()
            );
            assert!(context.0.interactionNotAllowed());
            let interactive = AuthContext::new("List saved wallet names", false);
            assert!(!interactive.0.interactionNotAllowed());
            let names = vault.names_query(&interactive);
            assert_eq!(
                value(&names, &symbol(kSecReturnAttributes).to_string()),
                Some(CFBoolean::true_value().as_CFType())
            );
            assert!(value(&names, &symbol(kSecReturnData).to_string()).is_none());
            assert!(value(&names, &symbol(kSecAttrAccount).to_string()).is_none());
        }
    }

    #[test]
    fn local_signer_and_wallet_use_separate_keychain_items() {
        let vault = Vault {
            group: "PREFIX.com.example.Wallet".into(),
        };
        let wallet = Dict::from_CFType_pairs(&vault.query(Some("public-test")));
        let signer =
            Dict::from_CFType_pairs(&vault.item_query(SIGNER_SERVICE, Some("public-test")));
        // SAFETY: Security exports these keys as process-lifetime CFString constants.
        unsafe {
            assert_ne!(
                wallet.find(symbol(kSecAttrService)),
                signer.find(symbol(kSecAttrService))
            );
            assert_eq!(
                signer.find(symbol(kSecAttrAccessGroup)),
                wallet.find(symbol(kSecAttrAccessGroup))
            );
            assert_eq!(
                value(&signer, &symbol(kSecAttrSynchronizable).to_string()),
                Some(CFBoolean::false_value().as_CFType())
            );
        }
    }

    #[test]
    fn delete_query_requires_the_authenticated_items_reference() {
        let context = AuthContext::new("Public deletion fixture", true);
        // SAFETY: Security exports these CFString constants for the lifetime of the process.
        unsafe {
            let account = (
                symbol(kSecAttrAccount),
                CFString::new("public-test").as_CFType(),
            );
            let key = symbol(kSecValuePersistentRef);
            let without_reference = Dict::from_CFType_pairs(std::slice::from_ref(&account));
            assert!(matches!(
                Vault::persistent_item_query(&without_reference, &context),
                Err(WalletError::Corrupt)
            ));
            let reference = CFData::from_buffer(b"test-reference").as_CFType();
            let item = Dict::from_CFType_pairs(&[account, (key.clone(), reference.clone())]);
            let query = Vault::persistent_item_query(&item, &context).unwrap();
            assert_eq!(*query.get(key), reference);
            assert!(!query.contains_key(&symbol(kSecAttrAccount)));
            assert_eq!(
                *query.get(symbol(kSecUseDataProtectionKeychain)),
                CFBoolean::true_value().as_CFType()
            );
        }
    }

    #[test]
    fn status_errors_do_not_expose_framework_messages() {
        assert_eq!(status(-34018), Err(WalletError::Configuration));
        assert_eq!(status(-25293), Err(WalletError::Authentication));
        assert_eq!(status(-25308), Err(WalletError::Authentication));
        assert_eq!(status(-25299), Err(WalletError::Duplicate));
        assert_eq!(status(-1), Err(WalletError::Keychain));
    }

    #[test]
    fn signing_requires_hardened_private_group_without_debug_exceptions() {
        let group = "PREFIX.com.example.Wallet";
        let dict = |groups: &[&str], flags: i64, debug: bool| {
            let groups: Vec<_> = groups
                .iter()
                .map(|s| CFString::new(s).as_CFType())
                .collect();
            let ent = Dict::from_CFType_pairs(&[
                (
                    CFString::new("keychain-access-groups"),
                    CFArray::from_CFTypes(&groups).as_CFType(),
                ),
                (
                    CFString::new("com.apple.application-identifier"),
                    CFString::new(group).as_CFType(),
                ),
                (
                    CFString::new("get-task-allow"),
                    CFBoolean::from(debug).as_CFType(),
                ),
            ]);
            // SAFETY: Security exports these keys as process-lifetime CFString constants.
            unsafe {
                Dict::from_CFType_pairs(&[
                    (symbol(kSecCodeInfoEntitlementsDict), ent.as_CFType()),
                    (symbol(kSecCodeInfoFlags), CFNumber::from(flags).as_CFType()),
                ])
            }
        };
        assert!(
            validate_signing(&dict(&[group], 0x10000, false), "com.example.Wallet", group).is_ok()
        );
        for info in [
            dict(&[group], 0, false),
            dict(&[group], 0x10002, false),
            dict(&[group, "PREFIX.other"], 0x10000, false),
            dict(&[group], 0x10000, true),
        ] {
            assert_eq!(
                validate_signing(&info, "com.example.Wallet", group),
                Err(WalletError::Configuration)
            );
        }
    }
}
