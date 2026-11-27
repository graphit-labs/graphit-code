//! Opaque continuation text: canonical unpadded URL-safe base64 of JSON fields.
//!
//! Use `#[serde(with = "graphit_core::opaque_cursor")]` on the field holding the
//! private cursor fields so the wire type is always a plain string.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de::DeserializeOwned};

#[derive(Debug)]
pub struct InvalidCursor;
impl std::fmt::Display for InvalidCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid cursor")
    }
}
impl std::error::Error for InvalidCursor {}

pub fn encode<T: Serialize>(fields: &T) -> String {
    // Serializing plain cursor fields to JSON cannot fail.
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(fields).unwrap_or_default())
}

pub fn decode<T: DeserializeOwned>(text: &str) -> Result<T, InvalidCursor> {
    let bytes = URL_SAFE_NO_PAD.decode(text).map_err(|_| InvalidCursor)?;
    if URL_SAFE_NO_PAD.encode(&bytes) != text {
        return Err(InvalidCursor);
    }
    serde_json::from_slice(&bytes).map_err(|_| InvalidCursor)
}

pub fn serialize<T: Serialize, S: Serializer>(
    fields: &T,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let bytes = serde_json::to_vec(fields).map_err(serde::ser::Error::custom)?;
    serializer.serialize_str(&URL_SAFE_NO_PAD.encode(bytes))
}

pub fn deserialize<'de, T: DeserializeOwned, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<T, D::Error> {
    decode(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    #[test]
    fn opaque_cursor_round_trips_and_rejects_noncanonical_text() {
        let text = super::encode(&(7u64, "a"));
        assert_eq!(
            super::decode::<(u64, String)>(&text).unwrap(),
            (7, "a".into())
        );
        assert!(super::decode::<(u64, String)>(&format!("{text}=")).is_err());
        assert!(super::decode::<(u64, String)>("not json").is_err());
    }
}
