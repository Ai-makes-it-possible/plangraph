//! Generation identities and proof verification for the signed completion bus.

use ring::signature::{Ed25519KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

const VERSION: u8 = 1;
const COMPLETION_DOMAIN: &[u8] = b"plangraph.completion.v1";
const RECEIPT_DOMAIN: &[u8] = b"plangraph.completion.receipt.v1";
const BROKER_PREFIX: &str = "completion-broker-";

/// Hash each field as an eight-byte big-endian length followed by its bytes.
fn id(domain: &[u8], fields: &[&[u8]]) -> String {
    let mut hash = Sha256::new();
    hash.update(domain);
    for field in fields {
        hash.update((field.len() as u64).to_be_bytes());
        hash.update(field);
    }
    faster_hex::hex_string(&hash.finalize()[..16])
}

/// The same accepted generation uses the same ID across retries and restarts.
pub fn completion_id(dispatcher: &str, run_id: &str, generation: u64) -> String {
    id(
        COMPLETION_DOMAIN,
        &[
            dispatcher.as_bytes(),
            run_id.as_bytes(),
            &generation.to_be_bytes(),
        ],
    )
}

pub fn is_broker_address(address: &str) -> bool {
    let Some(incarnation) = address.strip_prefix(BROKER_PREFIX) else {
        return false;
    };
    !incarnation.is_empty()
        && address.len() <= 64
        && address.ends_with(|c: char| c.is_ascii_alphanumeric())
        && incarnation
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
}

pub fn is_reserved_address(address: &str) -> bool {
    address.starts_with(BROKER_PREFIX)
}

fn lower_hex(text: &str, width: usize) -> bool {
    text.len() == width
        && text
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

pub fn is_message_id(text: &str) -> bool {
    lower_hex(text, 32)
}

/// Distinguish a completion generation from the assignment version of a reset waiter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Generation,
    WaiterVersion,
}

/// Fields independently reconstructed from the admitted intent and expected inbox entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionBinding {
    pub dispatcher: String,
    pub incarnation: String,
    pub kind: SubjectKind,
    pub version: u64,
    pub message_id: String,
    pub sequence: i64,
    pub inbox_digest: String,
    pub event_digest: String,
}

type BindingFields<T> = (T, T, SubjectKind, u64, T, i64, T, T);

impl CompletionBinding {
    fn validate(&self) -> Result<(), ReceiptError> {
        if self.dispatcher.trim().is_empty()
            || !is_broker_address(&format!("{BROKER_PREFIX}{}", self.incarnation))
            || !is_message_id(&self.message_id)
            || self.sequence <= 0
            || !lower_hex(&self.inbox_digest, 64)
            || !lower_hex(&self.event_digest, 64)
        {
            return Err(ReceiptError::Binding);
        }
        Ok(())
    }

    fn fields(&self) -> BindingFields<&str> {
        (
            &self.dispatcher,
            &self.incarnation,
            self.kind,
            self.version,
            &self.message_id,
            self.sequence,
            &self.inbox_digest,
            &self.event_digest,
        )
    }

    fn signing_bytes(&self) -> Vec<u8> {
        serde_json::to_vec(&(VERSION, self.fields())).expect("receipt fields serialize")
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReceiptError {
    #[error("invalid or noncanonical completion receipt")]
    Encoding,
    #[error("completion receipt does not bind the expected inbox entry")]
    Binding,
    #[error("completion receipt transport ID does not match the signed bytes")]
    TransportId,
    #[error("invalid proof for the admitted completion broker")]
    Proof,
}

/// The persisted receipt is compact JSON: [version, [bound fields], lowercase proof].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompletionReceipt {
    binding: CompletionBinding,
    proof: String,
}

impl CompletionReceipt {
    pub fn sign(binding: CompletionBinding, key: &Ed25519KeyPair) -> Result<Self, ReceiptError> {
        binding.validate()?;
        let proof = faster_hex::hex_string(key.sign(&binding.signing_bytes()).as_ref());
        Ok(Self { binding, proof })
    }

    pub fn parse(text: &str) -> Result<Self, ReceiptError> {
        let (version, fields, proof): (u8, BindingFields<String>, String) =
            serde_json::from_str(text).map_err(|_| ReceiptError::Encoding)?;
        if version != VERSION || !lower_hex(&proof, 128) {
            return Err(ReceiptError::Encoding);
        }
        let (
            dispatcher,
            incarnation,
            kind,
            version,
            message_id,
            sequence,
            inbox_digest,
            event_digest,
        ) = fields;
        let binding = CompletionBinding {
            dispatcher,
            incarnation,
            kind,
            version,
            message_id,
            sequence,
            inbox_digest,
            event_digest,
        };
        binding.validate()?;
        let receipt = Self { binding, proof };
        if receipt.to_text() != text {
            return Err(ReceiptError::Encoding);
        }
        Ok(receipt)
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string(&(VERSION, self.binding.fields(), &self.proof))
            .expect("signed receipt serializes")
    }

    pub fn message_id(&self) -> &str {
        &self.binding.message_id
    }

    pub fn transport_id(&self) -> String {
        id(RECEIPT_DOMAIN, &[self.to_text().as_bytes()])
    }

    /// Verify the reply before persisting it or settling the intent indexed by message ID.
    pub fn verify_settlement(
        &self,
        transport_id: &str,
        expected: &CompletionBinding,
        admitted_key: &[u8],
    ) -> Result<(), ReceiptError> {
        if self.transport_id() != transport_id {
            return Err(ReceiptError::TransportId);
        }
        if &self.binding != expected {
            return Err(ReceiptError::Binding);
        }
        let mut proof = [0; 64];
        faster_hex::hex_decode(self.proof.as_bytes(), &mut proof)
            .map_err(|_| ReceiptError::Encoding)?;
        UnparsedPublicKey::new(&ED25519, admitted_key)
            .verify(&self.binding.signing_bytes(), &proof)
            .map_err(|_| ReceiptError::Proof)
    }
}
