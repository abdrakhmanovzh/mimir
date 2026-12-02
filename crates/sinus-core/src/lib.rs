pub mod error;
pub mod resolver;
pub mod storage;

pub use error::*;
pub use resolver::*;
pub use storage::*;

#[must_use]
pub fn new_id() -> String {
    ulid::Ulid::new().to_string()
}
