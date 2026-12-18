//! The group key: AES-128-CCM over each beacon, keyed from a passphrase.

use aes::Aes128;
use ccm::Ccm;
use ccm::aead::{AeadInOut, KeyInit, Nonce, Tag};
use ccm::consts::{U8, U13};
use sha2::{Digest, Sha256};

type Cipher = Ccm<Aes128, U8, U13>;

/// Length of the authentication tag at the end of a packet.
pub const TAG_LEN: usize = 8;
pub const NONCE_LEN: usize = 13;

#[derive(Clone)]
pub struct GroupKey {
    cipher: Cipher,
    /// Sent in the clear, so a board can skip other groups' packets without
    /// trying to decrypt them; 16 bits, so it says little about the key.
    pub tag: u16,
}

impl core::fmt::Debug for GroupKey {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "GroupKey {{ tag: {:#06x} }}", self.tag)
    }
}

impl GroupKey {
    /// Derives the key from the group's passphrase. Everyone in the group
    /// types the same one; a long passphrase keeps outsiders from guessing
    /// it from captured packets.
    pub fn from_passphrase(passphrase: &str) -> Self {
        let mut hash = Sha256::new();
        hash.update(b"ferrovelo group key v1\0");
        hash.update(passphrase.trim().as_bytes());
        let digest = hash.finalize();
        let key: [u8; 16] = digest[..16].try_into().expect("16 bytes");
        GroupKey {
            cipher: Cipher::new(&key.into()),
            tag: u16::from_be_bytes([digest[16], digest[17]]),
        }
    }

    /// Encrypts `payload` in place, authenticating `header` with it;
    /// returns the tag to append.
    pub fn seal(
        &self,
        nonce: &[u8; NONCE_LEN],
        header: &[u8],
        payload: &mut [u8],
    ) -> [u8; TAG_LEN] {
        let tag = self
            .cipher
            .encrypt_inout_detached(&Nonce::<Cipher>::from(*nonce), header, payload.into())
            .expect("beacons are far below CCM's length limits");
        tag.into()
    }

    /// Decrypts `payload` in place if `tag` proves it and `header` came from
    /// the group unchanged.
    pub fn open(
        &self,
        nonce: &[u8; NONCE_LEN],
        header: &[u8],
        payload: &mut [u8],
        tag: &[u8; TAG_LEN],
    ) -> bool {
        self.cipher
            .decrypt_inout_detached(
                &Nonce::<Cipher>::from(*nonce),
                header,
                payload.into(),
                &Tag::<Cipher>::from(*tag),
            )
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_tamper_detection() {
        let key = GroupKey::from_passphrase("sunday coffee ride");
        let nonce = [7u8; NONCE_LEN];
        let header = b"head";
        let mut data = *b"position data!";
        let tag = key.seal(&nonce, header, &mut data);
        assert_ne!(&data, b"position data!");
        let sealed = data;
        assert!(key.open(&nonce, header, &mut data, &tag));
        assert_eq!(&data, b"position data!");

        // A changed header, payload, tag or key fails.
        let mut d = sealed;
        assert!(!key.open(&nonce, b"Head", &mut d, &tag));
        let mut d = sealed;
        d[0] ^= 1;
        assert!(!key.open(&nonce, header, &mut d, &tag));
        let mut d = sealed;
        let mut t = tag;
        t[7] ^= 0x80;
        assert!(!key.open(&nonce, header, &mut d, &t));
        let other = GroupKey::from_passphrase("saturday race");
        let mut d = sealed;
        assert!(!other.open(&nonce, header, &mut d, &tag));
    }

    #[test]
    fn passphrase_ignores_surrounding_space() {
        let a = GroupKey::from_passphrase("  sunday coffee ride\n");
        let b = GroupKey::from_passphrase("sunday coffee ride");
        assert_eq!(a.tag, b.tag);
        assert_ne!(GroupKey::from_passphrase("other").tag, a.tag);
    }
}
