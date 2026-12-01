pub use wallet_crypto::error::HelperError as Failure;

pub type Result<T> = std::result::Result<T, Failure>;
