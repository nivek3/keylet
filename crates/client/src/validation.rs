//! Decode SDK requests before discovering the app or opening a session.

use super::{
    BridgeResult, ClientError,
    ClientError::{InvalidSignerRequest, InvalidWalletSelection},
    protocol,
};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error},
};
use serde_json::Value;
use wallet_crypto::{Curve, MAX_SIGNER_PAYLOAD_BYTES, decode_hex, valid_wallet_name};

fn request<T: DeserializeOwned>(input: &Value, error: ClientError) -> BridgeResult<T> {
    // Serde structs also accept positional arrays.
    if !input.is_object() {
        return Err(error);
    }
    T::deserialize(input).map_err(|_| error)
}

fn name<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let name = String::deserialize(deserializer)?;
    if !valid_wallet_name(&name) {
        return Err(D::Error::custom("invalid name"));
    }
    Ok(name)
}

// Only an omitted field defaults to None. A present cap must be a safe integer.
fn auth_ttl<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if !(0.0..=9_007_199_254_740_991.0).contains(&value) || value.fract() != 0.0 {
        return Err(D::Error::custom("invalid authTTL"));
    }
    Ok(Some(value as u64))
}

pub(super) struct WalletSelection {
    pub name: String,
    pub curve: Curve,
    pub path: String,
    pub authentication_ttl: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WalletSelectionInput {
    #[serde(deserialize_with = "name")]
    name: String,
    #[serde(deserialize_with = "protocol::curve")]
    curve: Curve,
    #[serde(default, deserialize_with = "protocol::present")]
    index: Option<f64>,
    #[serde(default, deserialize_with = "protocol::present")]
    path: Option<String>,
    #[serde(default, rename = "authTTL", deserialize_with = "auth_ttl")]
    auth_ttl: Option<u64>,
}

pub(super) fn wallet(input: &Value) -> BridgeResult<WalletSelection> {
    let WalletSelectionInput {
        name,
        curve,
        index,
        path,
        auth_ttl,
    } = request(input, InvalidWalletSelection)?;
    let path = match (path, index) {
        (Some(path), None) => path,
        (None, index) if curve == Curve::Secp256k1 => {
            let index = index.unwrap_or_default();
            if !(0.0..2_147_483_648.0).contains(&index) || index.fract() != 0.0 {
                return Err(InvalidWalletSelection);
            }
            format!("m/44'/60'/0'/0/{}", index as u32)
        }
        _ => return Err(InvalidWalletSelection),
    };
    if !curve.valid_wallet_path(&path) {
        return Err(InvalidWalletSelection);
    }
    Ok(WalletSelection {
        name,
        curve,
        path,
        // The wallet bridge requires an explicit argument even without a caller cap.
        authentication_ttl: auth_ttl.unwrap_or(u64::MAX),
    })
}

pub(super) struct SignRequest {
    pub name: String,
    pub payload: Vec<u8>,
    pub ttl: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignInput {
    #[serde(deserialize_with = "name")]
    name: String,
    payload: String,
    #[serde(default, rename = "authTTL", deserialize_with = "auth_ttl")]
    auth_ttl: Option<u64>,
}

pub(super) fn sign(input: &Value) -> BridgeResult<SignRequest> {
    let SignInput {
        name,
        payload,
        auth_ttl,
    } = request(input, InvalidSignerRequest)?;
    let payload = decode_hex(&payload)
        .filter(|payload| (1..=MAX_SIGNER_PAYLOAD_BYTES).contains(&payload.len()))
        .ok_or(InvalidSignerRequest)?;
    Ok(SignRequest {
        name,
        payload,
        ttl: auth_ttl,
    })
}

pub(super) fn public_key(input: &Value) -> BridgeResult<String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PublicKeyInput {
        #[serde(deserialize_with = "name")]
        name: String,
    }
    let PublicKeyInput { name } = request(input, InvalidSignerRequest)?;
    Ok(name)
}
