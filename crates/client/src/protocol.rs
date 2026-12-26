use super::{BridgeResult, ClientError};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, IntoDeserializer},
};
use wallet_crypto::Curve;

pub(super) fn reply<T: DeserializeOwned>(line: &[u8], err: &[u8]) -> BridgeResult<T> {
    // Require an object (Serde structs also accept arrays). Decode directly
    // so a map cannot silently overwrite a repeated field.
    if !err.iter().all(u8::is_ascii_whitespace) || !line.trim_ascii_start().starts_with(b"{") {
        return Err(ClientError::InvalidHelperResponse);
    }
    // Validate the entire frame, including strings in fields Serde skips.
    let text = std::str::from_utf8(line).map_err(|_| ClientError::InvalidHelperResponse)?;
    serde_json::from_str(text).map_err(|_| ClientError::InvalidHelperResponse)
}

// With serde(default), a missing field is None. Present values must decode as T.
pub(super) fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

pub(super) fn curve<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Curve, D::Error> {
    // The wire format only accepts a string, including for unit enum variants.
    Curve::deserialize(String::deserialize(deserializer)?.into_deserializer())
}
