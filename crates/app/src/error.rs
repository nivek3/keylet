pub use wallet_crypto::error::WalletError as Failure;

pub type Result<T> = std::result::Result<T, Failure>;
