pub use wallet_crypto::error::WalletError;

pub type Result<T> = std::result::Result<T, WalletError>;
