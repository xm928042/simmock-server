use std::fmt;
use std::sync::OnceLock;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use base64::Engine;
use chrono::Utc;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::rngs::OsRng;
use rand::RngCore;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::error::ServerError;

/// Prefix for AES-256-GCM encrypted values stored in PostgreSQL.
pub const SMENC_PREFIX: &str = "smenc:";

/// Prefix for SimMock project service tokens.
pub const PROJECT_TOKEN_PREFIX: &str = "smp_";

/// Prefix for revocable SimMock user tokens (`smu_`).
pub const USER_TOKEN_PREFIX: &str = "smu_";

const HKDF_SALT: &[u8] = b"simmock-server-hkdf";
const DEFAULT_ARGON2_MEMORY_KIB: u32 = 19_456;
const DEFAULT_ARGON2_TIME_COST: u32 = 2;
const DEFAULT_ARGON2_LANES: u32 = 1;
const DEFAULT_ARGON2_TAG_LEN: usize = 32;
const DEFAULT_ARGON2_SALT_LEN: usize = 16;

const MAX_ARGON2_MEMORY_KIB: u32 = 1_048_576;
const MAX_ARGON2_TIME_COST: u32 = 100;
const MAX_ARGON2_LANES: u32 = 64;

const MAX_VERIFY_PHC_LEN: usize = 512;
const MAX_VERIFY_ARGON2_MEMORY_KIB: u32 = 262_144; // 256 MiB ceiling for stored PHC hashes
const MAX_VERIFY_ARGON2_TIME_COST: u32 = 16;
const MAX_VERIFY_ARGON2_LANES: u32 = 16;
const MIN_VERIFY_SALT_LEN: usize = 8;
const MAX_VERIFY_SALT_LEN: usize = 64;
const MIN_VERIFY_TAG_LEN: usize = 16;
const MAX_VERIFY_TAG_LEN: usize = 64;

const ARGON2_VERSION: u32 = 0x13;
const ARGON2_TYPE_ID: u32 = 2;
const ARGON2_BLOCK_U64_LEN: usize = 128;
const ARGON2_BLOCK_BYTES: usize = 1024;
const ARGON2_ADDRESSES_IN_BLOCK: usize = 128;

// ============================================================================
// RFC 7693 Blake2b (Pure Safe Rust)
// ============================================================================

const BLAKE2B_IV: [u64; 8] = [
    0x6a09_e667_f3bc_c908,
    0xbb67_ae85_84ca_a73b,
    0x3c6e_f372_fe94_f82b,
    0xa54f_f53a_5f1d_36f1,
    0x510e_527f_ade6_82d1,
    0x9b05_688c_2b3e_6c1f,
    0x1f83_d9ab_fb41_bd6b,
    0x5be0_cd19_137e_2179,
];

const BLAKE2B_SIGMA: [[usize; 16]; 12] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
];

struct Blake2b {
    h: [u64; 8],
    t: u128,
    buf: [u8; 128],
    buf_len: usize,
    out_len: usize,
}

impl Drop for Blake2b {
    fn drop(&mut self) {
        self.h.zeroize();
        self.buf.zeroize();
    }
}

impl Blake2b {
    fn new(out_len: usize) -> Result<Self, ServerError> {
        if out_len == 0 || out_len > 64 {
            return Err(ServerError::crypto_error(
                "Blake2b 输出长度无效",
                "Invalid Blake2b output length",
            ));
        }
        let mut h = BLAKE2B_IV;
        h[0] ^= 0x0101_0000 ^ (out_len as u64);
        Ok(Self {
            h,
            t: 0,
            buf: [0u8; 128],
            buf_len: 0,
            out_len,
        })
    }

    #[inline]
    fn g(v: &mut [u64; 16], a: usize, b: usize, c: usize, d: usize, x: u64, y: u64) {
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(x);
        v[d] = (v[d] ^ v[a]).rotate_right(32);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(24);
        v[a] = v[a].wrapping_add(v[b]).wrapping_add(y);
        v[d] = (v[d] ^ v[a]).rotate_right(16);
        v[c] = v[c].wrapping_add(v[d]);
        v[b] = (v[b] ^ v[c]).rotate_right(63);
    }

    fn compress(&mut self, block: &[u8; 128], last: bool) {
        let mut v = [0u64; 16];
        v[..8].copy_from_slice(&self.h);
        v[8..].copy_from_slice(&BLAKE2B_IV);
        v[12] ^= self.t as u64;
        v[13] ^= (self.t >> 64) as u64;
        if last {
            v[14] = !v[14];
        }

        let mut m = [0u64; 16];
        for (i, chunk) in block.as_chunks::<8>().0.iter().enumerate() {
            m[i] = u64::from_le_bytes(*chunk);
        }

        for sigma in &BLAKE2B_SIGMA {
            Self::g(&mut v, 0, 4, 8, 12, m[sigma[0]], m[sigma[1]]);
            Self::g(&mut v, 1, 5, 9, 13, m[sigma[2]], m[sigma[3]]);
            Self::g(&mut v, 2, 6, 10, 14, m[sigma[4]], m[sigma[5]]);
            Self::g(&mut v, 3, 7, 11, 15, m[sigma[6]], m[sigma[7]]);
            Self::g(&mut v, 0, 5, 10, 15, m[sigma[8]], m[sigma[9]]);
            Self::g(&mut v, 1, 6, 11, 12, m[sigma[10]], m[sigma[11]]);
            Self::g(&mut v, 2, 7, 8, 13, m[sigma[12]], m[sigma[13]]);
            Self::g(&mut v, 3, 4, 9, 14, m[sigma[14]], m[sigma[15]]);
        }

        for i in 0..8 {
            self.h[i] ^= v[i] ^ v[i + 8];
        }

        v.zeroize();
        m.zeroize();
    }

    fn update(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if self.buf_len == 128 {
                self.t = self.t.wrapping_add(128);
                let block = self.buf;
                self.compress(&block, false);
                self.buf_len = 0;
            }
            let take = (128 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
        }
    }

    fn finalize(mut self) -> Zeroizing<Vec<u8>> {
        self.t = self.t.wrapping_add(self.buf_len as u128);
        for b in &mut self.buf[self.buf_len..] {
            *b = 0;
        }
        let block = self.buf;
        self.compress(&block, true);

        let mut out = Zeroizing::new(Vec::with_capacity(self.out_len));
        for word in &self.h {
            if out.len() >= self.out_len {
                break;
            }
            let bytes = word.to_le_bytes();
            let take = (self.out_len - out.len()).min(8);
            out.extend_from_slice(&bytes[..take]);
        }
        out
    }
}

fn blake2b_long(out_len: usize, input: &[u8]) -> Result<Zeroizing<Vec<u8>>, ServerError> {
    let out_len_u32 = u32::try_from(out_len).map_err(|_| {
        ServerError::crypto_error(
            "Blake2b-long 输出长度超出范围",
            "Blake2b-long output length out of range",
        )
    })?;
    if out_len == 0 {
        return Err(ServerError::crypto_error(
            "Blake2b-long 输出长度不能为 0",
            "Blake2b-long output length must be non-zero",
        ));
    }

    if out_len <= 64 {
        let mut hasher = Blake2b::new(out_len)?;
        hasher.update(&out_len_u32.to_le_bytes());
        hasher.update(input);
        return Ok(hasher.finalize());
    }

    let mut out = Zeroizing::new(Vec::with_capacity(out_len));
    let mut hasher = Blake2b::new(64)?;
    hasher.update(&out_len_u32.to_le_bytes());
    hasher.update(input);
    let mut prev = hasher.finalize();
    out.extend_from_slice(&prev[..32]);

    let mut remaining = out_len - 32;
    while remaining > 64 {
        let mut h = Blake2b::new(64)?;
        h.update(&prev);
        prev = h.finalize();
        out.extend_from_slice(&prev[..32]);
        remaining -= 32;
    }

    let mut final_h = Blake2b::new(remaining)?;
    final_h.update(&prev);
    let tail = final_h.finalize();
    out.extend_from_slice(&tail);

    Ok(out)
}

// ============================================================================
// RFC 9106 Argon2id (Pure Safe Rust)
// ============================================================================

#[derive(Clone)]
struct Argon2Block([u64; ARGON2_BLOCK_U64_LEN]);

impl Argon2Block {
    const fn zero() -> Self {
        Self([0u64; ARGON2_BLOCK_U64_LEN])
    }

    fn from_le_bytes(bytes: &[u8]) -> Result<Self, ServerError> {
        if bytes.len() != ARGON2_BLOCK_BYTES {
            return Err(ServerError::crypto_error(
                "Argon2 块长度无效",
                "Invalid Argon2 block length",
            ));
        }
        let mut words = [0u64; ARGON2_BLOCK_U64_LEN];
        for (i, chunk) in bytes.as_chunks::<8>().0.iter().enumerate() {
            words[i] = u64::from_le_bytes(*chunk);
        }
        Ok(Self(words))
    }

    fn write_le_bytes(&self, out: &mut [u8]) {
        for (i, word) in self.0.iter().enumerate() {
            let start = i * 8;
            if start + 8 <= out.len() {
                out[start..start + 8].copy_from_slice(&word.to_le_bytes());
            }
        }
    }

    fn xor_assign(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter()) {
            *a ^= *b;
        }
    }
}

impl Drop for Argon2Block {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[inline]
fn f_blamka(x: u64, y: u64) -> u64 {
    let xy = (x as u32 as u64).wrapping_mul(y as u32 as u64);
    x.wrapping_add(y).wrapping_add(xy.wrapping_mul(2))
}

#[inline]
fn gb(a: &mut u64, b: &mut u64, c: &mut u64, d: &mut u64) {
    *a = f_blamka(*a, *b);
    *d = (*d ^ *a).rotate_right(32);
    *c = f_blamka(*c, *d);
    *b = (*b ^ *c).rotate_right(24);
    *a = f_blamka(*a, *b);
    *d = (*d ^ *a).rotate_right(16);
    *c = f_blamka(*c, *d);
    *b = (*b ^ *c).rotate_right(63);
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn blamka_p(v: &mut [u64; 16]) {
    let [mut v0, mut v1, mut v2, mut v3, mut v4, mut v5, mut v6, mut v7, mut v8, mut v9, mut v10, mut v11, mut v12, mut v13, mut v14, mut v15] =
        *v;

    gb(&mut v0, &mut v4, &mut v8, &mut v12);
    gb(&mut v1, &mut v5, &mut v9, &mut v13);
    gb(&mut v2, &mut v6, &mut v10, &mut v14);
    gb(&mut v3, &mut v7, &mut v11, &mut v15);

    gb(&mut v0, &mut v5, &mut v10, &mut v15);
    gb(&mut v1, &mut v6, &mut v11, &mut v12);
    gb(&mut v2, &mut v7, &mut v8, &mut v13);
    gb(&mut v3, &mut v4, &mut v9, &mut v14);

    *v = [
        v0, v1, v2, v3, v4, v5, v6, v7, v8, v9, v10, v11, v12, v13, v14, v15,
    ];
}

fn argon2_compress(x: &Argon2Block, y: &Argon2Block) -> Argon2Block {
    let mut r = Argon2Block::zero();
    for i in 0..ARGON2_BLOCK_U64_LEN {
        r.0[i] = x.0[i] ^ y.0[i];
    }
    let mut z = r.clone();

    // Apply P row-wise (8 rows of 16 u64 words)
    for row in 0..8 {
        let base = row * 16;
        let mut slice = [0u64; 16];
        slice.copy_from_slice(&z.0[base..base + 16]);
        blamka_p(&mut slice);
        z.0[base..base + 16].copy_from_slice(&slice);
    }

    // Apply P column-wise (8 columns of 8 128-bit registers)
    for col in 0..8 {
        let c2 = col * 2;
        let mut slice = [
            z.0[c2],
            z.0[c2 + 1],
            z.0[16 + c2],
            z.0[16 + c2 + 1],
            z.0[32 + c2],
            z.0[32 + c2 + 1],
            z.0[48 + c2],
            z.0[48 + c2 + 1],
            z.0[64 + c2],
            z.0[64 + c2 + 1],
            z.0[80 + c2],
            z.0[80 + c2 + 1],
            z.0[96 + c2],
            z.0[96 + c2 + 1],
            z.0[112 + c2],
            z.0[112 + c2 + 1],
        ];
        blamka_p(&mut slice);
        z.0[c2] = slice[0];
        z.0[c2 + 1] = slice[1];
        z.0[16 + c2] = slice[2];
        z.0[16 + c2 + 1] = slice[3];
        z.0[32 + c2] = slice[4];
        z.0[32 + c2 + 1] = slice[5];
        z.0[48 + c2] = slice[6];
        z.0[48 + c2 + 1] = slice[7];
        z.0[64 + c2] = slice[8];
        z.0[64 + c2 + 1] = slice[9];
        z.0[80 + c2] = slice[10];
        z.0[80 + c2 + 1] = slice[11];
        z.0[96 + c2] = slice[12];
        z.0[96 + c2 + 1] = slice[13];
        z.0[112 + c2] = slice[14];
        z.0[112 + c2 + 1] = slice[15];
    }

    z.xor_assign(&r);
    z
}

fn next_address_block(
    input_block: &mut Argon2Block,
    zero_block: &Argon2Block,
) -> Argon2Block {
    input_block.0[6] = input_block.0[6].wrapping_add(1);
    let tmp = argon2_compress(zero_block, input_block);
    argon2_compress(zero_block, &tmp)
}

struct RefIndexPosition {
    pass: u32,
    slice: u32,
    lane: usize,
    lanes: usize,
    segment_length: usize,
    lane_length: usize,
    index: usize,
}

fn compute_ref_index(pos: RefIndexPosition, j1: u32, j2: u32) -> (usize, usize) {
    let ref_lane = if pos.pass == 0 && pos.slice == 0 {
        pos.lane
    } else {
        (j2 as usize) % pos.lanes
    };

    let same_lane = ref_lane == pos.lane;
    let slice_usize = pos.slice as usize;

    let window_size = if pos.pass == 0 {
        if pos.slice == 0 {
            pos.index.saturating_sub(1)
        } else if same_lane {
            slice_usize * pos.segment_length + pos.index - 1
        } else {
            slice_usize * pos.segment_length - usize::from(pos.index == 0)
        }
    } else if same_lane {
        pos.lane_length - pos.segment_length + pos.index - 1
    } else {
        pos.lane_length - pos.segment_length - usize::from(pos.index == 0)
    };

    let mut rel_pos = j1 as u64;
    rel_pos = (rel_pos * rel_pos) >> 32;
    let w_u64 = window_size as u64;
    rel_pos = w_u64 - 1 - ((w_u64 * rel_pos) >> 32);

    let start_pos = if pos.pass == 0 || pos.slice == 3 {
        0
    } else {
        (slice_usize + 1) * pos.segment_length
    };

    let ref_index = (start_pos + rel_pos as usize) % pos.lane_length;
    (ref_lane, ref_index)
}

/// Computes raw RFC 9106 Argon2id output bytes.
#[allow(clippy::too_many_arguments)]
pub fn argon2id_raw(
    password: &[u8],
    salt: &[u8],
    secret: &[u8],
    ad: &[u8],
    m_kib: u32,
    t_cost: u32,
    lanes: u32,
    tag_len: usize,
) -> Result<Zeroizing<Vec<u8>>, ServerError> {
    if lanes == 0 || lanes > MAX_ARGON2_LANES {
        return Err(ServerError::crypto_error(
            "Argon2id 并行度参数无效",
            "Invalid Argon2id lanes parameter",
        ));
    }
    if t_cost == 0 || t_cost > MAX_ARGON2_TIME_COST {
        return Err(ServerError::crypto_error(
            "Argon2id 迭代次数参数无效",
            "Invalid Argon2id time cost parameter",
        ));
    }
    let min_mem = lanes.saturating_mul(8);
    if m_kib < min_mem || m_kib > MAX_ARGON2_MEMORY_KIB {
        return Err(ServerError::crypto_error(
            "Argon2id 内存参数超出允许范围",
            "Argon2id memory parameter out of allowed range",
        ));
    }
    if salt.len() < 8 {
        return Err(ServerError::crypto_error(
            "Argon2id 盐长度至少需要 8 字节",
            "Argon2id salt must be at least 8 bytes",
        ));
    }
    if !(4..=1024).contains(&tag_len) {
        return Err(ServerError::crypto_error(
            "Argon2id 输出摘要长度无效",
            "Invalid Argon2id tag length",
        ));
    }

    let p_len = u32::try_from(password.len()).map_err(|_| {
        ServerError::crypto_error("密码长度超出限制", "Password length exceeds limit")
    })?;
    let s_len = u32::try_from(salt.len()).map_err(|_| {
        ServerError::crypto_error("盐长度超出限制", "Salt length exceeds limit")
    })?;
    let k_len = u32::try_from(secret.len()).map_err(|_| {
        ServerError::crypto_error("密钥长度超出限制", "Secret length exceeds limit")
    })?;
    let x_len = u32::try_from(ad.len()).map_err(|_| {
        ServerError::crypto_error("附加数据长度超出限制", "Associated data length exceeds limit")
    })?;
    let t_len_u32 = u32::try_from(tag_len).map_err(|_| {
        ServerError::crypto_error("输出长度超出限制", "Tag length exceeds limit")
    })?;

    let lanes_usize = lanes as usize;
    let four_lanes = 4usize * lanes_usize;
    let segment_length = (m_kib as usize) / four_lanes;
    let lane_length = segment_length * 4;
    let memory_blocks = lane_length * lanes_usize;

    // Step 1: Compute H_0 (64 bytes)
    let mut h0_hasher = Blake2b::new(64)?;
    h0_hasher.update(&lanes.to_le_bytes());
    h0_hasher.update(&t_len_u32.to_le_bytes());
    h0_hasher.update(&m_kib.to_le_bytes());
    h0_hasher.update(&t_cost.to_le_bytes());
    h0_hasher.update(&ARGON2_VERSION.to_le_bytes());
    h0_hasher.update(&ARGON2_TYPE_ID.to_le_bytes());
    h0_hasher.update(&p_len.to_le_bytes());
    h0_hasher.update(password);
    h0_hasher.update(&s_len.to_le_bytes());
    h0_hasher.update(salt);
    h0_hasher.update(&k_len.to_le_bytes());
    h0_hasher.update(secret);
    h0_hasher.update(&x_len.to_le_bytes());
    h0_hasher.update(ad);
    let h0 = h0_hasher.finalize();

    // Step 2: Allocate memory and fill first two blocks per lane
    let mut memory = vec![Argon2Block::zero(); memory_blocks];
    let mut seed_buf = Zeroizing::new([0u8; 72]);
    seed_buf[..64].copy_from_slice(&h0);

    for lane in 0..lanes_usize {
        let lane_u32 = lane as u32;
        seed_buf[68..72].copy_from_slice(&lane_u32.to_le_bytes());

        seed_buf[64..68].copy_from_slice(&0u32.to_le_bytes());
        let b0_bytes = blake2b_long(ARGON2_BLOCK_BYTES, &seed_buf[..])?;
        memory[lane * lane_length] = Argon2Block::from_le_bytes(&b0_bytes)?;

        seed_buf[64..68].copy_from_slice(&1u32.to_le_bytes());
        let b1_bytes = blake2b_long(ARGON2_BLOCK_BYTES, &seed_buf[..])?;
        memory[lane * lane_length + 1] = Argon2Block::from_le_bytes(&b1_bytes)?;
    }

    // Step 3: Fill segments across passes
    let zero_block = Argon2Block::zero();
    for pass in 0..t_cost {
        for slice in 0..4u32 {
            let data_independent = pass == 0 && slice < 2;
            let starting_index = if pass == 0 && slice == 0 { 2 } else { 0 };

            for lane in 0..lanes_usize {
                let mut input_block = Argon2Block::zero();
                let mut address_block = Argon2Block::zero();
                if data_independent {
                    input_block.0[0] = pass as u64;
                    input_block.0[1] = lane as u64;
                    input_block.0[2] = slice as u64;
                    input_block.0[3] = memory_blocks as u64;
                    input_block.0[4] = t_cost as u64;
                    input_block.0[5] = ARGON2_TYPE_ID as u64;
                    input_block.0[6] = 0;

                    if starting_index % ARGON2_ADDRESSES_IN_BLOCK != 0 {
                        address_block = next_address_block(&mut input_block, &zero_block);
                    }
                }

                let lane_base = lane * lane_length;
                let slice_offset = (slice as usize) * segment_length;

                for index in starting_index..segment_length {
                    let curr_index = slice_offset + index;
                    let prev_index = if curr_index == 0 {
                        lane_length - 1
                    } else {
                        curr_index - 1
                    };

                    let (j1, j2) = if data_independent {
                        let addr_slot = index % ARGON2_ADDRESSES_IN_BLOCK;
                        if addr_slot == 0 {
                            address_block = next_address_block(&mut input_block, &zero_block);
                        }
                        let addr_word = address_block.0[addr_slot];
                        (addr_word as u32, (addr_word >> 32) as u32)
                    } else {
                        let word = memory[lane_base + prev_index].0[0];
                        (word as u32, (word >> 32) as u32)
                    };

                    let (ref_lane, ref_index) = compute_ref_index(
                        RefIndexPosition {
                            pass,
                            slice,
                            lane,
                            lanes: lanes_usize,
                            segment_length,
                            lane_length,
                            index,
                        },
                        j1,
                        j2,
                    );

                    let next_block = argon2_compress(
                        &memory[lane_base + prev_index],
                        &memory[ref_lane * lane_length + ref_index],
                    );

                    if pass == 0 {
                        memory[lane_base + curr_index] = next_block;
                    } else {
                        memory[lane_base + curr_index].xor_assign(&next_block);
                    }
                }
            }
        }
    }

    // Step 4: Finalize XOR of last blocks in each lane and run Blake2b-long
    let mut final_block = Argon2Block::zero();
    for lane in 0..lanes_usize {
        let last_idx = lane * lane_length + (lane_length - 1);
        final_block.xor_assign(&memory[last_idx]);
    }

    let mut final_bytes = Zeroizing::new(vec![0u8; ARGON2_BLOCK_BYTES]);
    final_block.write_le_bytes(&mut final_bytes);
    blake2b_long(tag_len, &final_bytes)
}

/// Hashes a user password with Argon2id into a standard PHC string.
pub fn hash_password(password: &str) -> Result<String, ServerError> {
    let mut salt = Zeroizing::new([0u8; DEFAULT_ARGON2_SALT_LEN]);
    OsRng.fill_bytes(&mut *salt);

    let digest = argon2id_raw(
        password.as_bytes(),
        &*salt,
        &[],
        &[],
        DEFAULT_ARGON2_MEMORY_KIB,
        DEFAULT_ARGON2_TIME_COST,
        DEFAULT_ARGON2_LANES,
        DEFAULT_ARGON2_TAG_LEN,
    )?;

    let salt_b64 = STANDARD_NO_PAD.encode(*salt);
    let digest_b64 = STANDARD_NO_PAD.encode(&*digest);

    Ok(format!(
        "$argon2id$v=19$m={DEFAULT_ARGON2_MEMORY_KIB},t={DEFAULT_ARGON2_TIME_COST},p={DEFAULT_ARGON2_LANES}${salt_b64}${digest_b64}"
    ))
}

fn parse_argon2_params(params_str: &str) -> Result<(u32, u32, u32), ServerError> {
    let mut m: Option<u32> = None;
    let mut t: Option<u32> = None;
    let mut p: Option<u32> = None;

    for part in params_str.split(',') {
        let (k, v) = part.split_once('=').ok_or_else(|| {
            ServerError::crypto_error("Argon2id 参数格式无效", "Invalid Argon2id parameter format")
        })?;
        let parsed = v.parse::<u32>().map_err(|_| {
            ServerError::crypto_error("Argon2id 参数数值无效", "Invalid Argon2id parameter value")
        })?;
        match k {
            "m" if m.is_none() => m = Some(parsed),
            "t" if t.is_none() => t = Some(parsed),
            "p" if p.is_none() => p = Some(parsed),
            _ => {
                return Err(ServerError::crypto_error(
                    "Argon2id 参数重复或未知",
                    "Duplicate or unknown Argon2id parameter",
                ))
            }
        }
    }

    match (m, t, p) {
        (Some(m_val), Some(t_val), Some(p_val)) => Ok((m_val, t_val, p_val)),
        _ => Err(ServerError::crypto_error(
            "Argon2id 缺少必要参数",
            "Missing required Argon2id parameters",
        )),
    }
}

/// Verifies a plaintext password against a stored Argon2id PHC string in constant time.
pub fn verify_password(password: &str, phc_hash: &str) -> Result<bool, ServerError> {
    if phc_hash.len() > MAX_VERIFY_PHC_LEN {
        return Err(ServerError::crypto_error(
            "Argon2id PHC 字符串长度超出安全上限",
            "Argon2id PHC hash exceeds maximum allowed length",
        ));
    }

    let parts: Vec<&str> = phc_hash.split('$').collect();
    if parts.len() != 6 || !parts[0].is_empty() || parts[1] != "argon2id" || parts[2] != "v=19" {
        return Err(ServerError::crypto_error(
            "不支持或损坏的 Argon2id PHC 格式",
            "Unsupported or malformed Argon2id PHC hash",
        ));
    }

    let (m_kib, t_cost, lanes) = parse_argon2_params(parts[3])?;
    if lanes == 0
        || lanes > MAX_VERIFY_ARGON2_LANES
        || t_cost == 0
        || t_cost > MAX_VERIFY_ARGON2_TIME_COST
        || m_kib < 8 * lanes
        || m_kib > MAX_VERIFY_ARGON2_MEMORY_KIB
    {
        return Err(ServerError::crypto_error(
            "Argon2id PHC 参数超出允许的安全范围",
            "Argon2id PHC parameters exceed allowed security limits",
        ));
    }

    let salt = Zeroizing::new(STANDARD_NO_PAD.decode(parts[4]).map_err(|_| {
        ServerError::crypto_error("Argon2id 盐值 Base64 解码失败", "Invalid Argon2id salt encoding")
    })?);
    if !(MIN_VERIFY_SALT_LEN..=MAX_VERIFY_SALT_LEN).contains(&salt.len()) {
        return Err(ServerError::crypto_error(
            "Argon2id 盐值长度超出允许范围",
            "Argon2id salt length out of allowed range",
        ));
    }

    let expected_digest = Zeroizing::new(STANDARD_NO_PAD.decode(parts[5]).map_err(|_| {
        ServerError::crypto_error(
            "Argon2id 摘要 Base64 解码失败",
            "Invalid Argon2id digest encoding",
        )
    })?);
    if !(MIN_VERIFY_TAG_LEN..=MAX_VERIFY_TAG_LEN).contains(&expected_digest.len()) {
        return Err(ServerError::crypto_error(
            "Argon2id 摘要长度超出允许范围",
            "Argon2id digest length out of allowed range",
        ));
    }

    let actual_digest = argon2id_raw(
        password.as_bytes(),
        &salt,
        &[],
        &[],
        m_kib,
        t_cost,
        lanes,
        expected_digest.len(),
    )?;

    Ok(bool::from(actual_digest.as_slice().ct_eq(&expected_digest)))
}

// ============================================================================
// HKDF-SHA256 + AES-256-GCM with AAD (`smenc:`)
// ============================================================================

fn derive_aes_key(
    master_key: &str,
    domain: &str,
    is_decrypt: bool,
) -> Result<Zeroizing<[u8; 32]>, ServerError> {
    if master_key.is_empty() || domain.is_empty() {
        return Err(if is_decrypt {
            ServerError::decryption_failed()
        } else {
            ServerError::crypto_error(
                "主密钥或派生域不能为空",
                "Master key and HKDF domain must not be empty",
            )
        });
    }

    let hk = Hkdf::<Sha256>::new(Some(HKDF_SALT), master_key.as_bytes());
    let mut okm = Zeroizing::new([0u8; 32]);
    hk.expand(domain.as_bytes(), &mut *okm).map_err(|_| {
        if is_decrypt {
            ServerError::decryption_failed()
        } else {
            ServerError::crypto_error(
                "HKDF 密钥派生失败",
                "HKDF key derivation failed",
            )
        }
    })?;
    Ok(okm)
}

/// Encrypts `plaintext` with AES-256-GCM using a domain-derived HKDF-SHA256 key and AAD binding.
pub fn encrypt_with_aad(
    master_key: &str,
    domain: &str,
    aad: &str,
    plaintext: &str,
) -> Result<String, ServerError> {
    let key_bytes = derive_aes_key(master_key, domain, false)?;
    let cipher = Aes256Gcm::new_from_slice(&*key_bytes).map_err(|_| {
        ServerError::crypto_error("初始化 AES-256-GCM 失败", "Failed to initialize AES-256-GCM")
    })?;

    let mut nonce_bytes = [0u8; 12];
    OsRng.fill_bytes(&mut nonce_bytes);
    let nonce = Nonce::from_slice(&nonce_bytes);

    let ciphertext = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext.as_bytes(),
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| {
            ServerError::crypto_error("AES-256-GCM 加密失败", "AES-256-GCM encryption failed")
        })?;

    Ok(format!(
        "{SMENC_PREFIX}{}.{}",
        STANDARD_NO_PAD.encode(nonce_bytes),
        STANDARD_NO_PAD.encode(ciphertext)
    ))
}

/// Decrypts a `smenc:` ciphertext with AES-256-GCM and verifies the bound AAD context.
pub fn decrypt_with_aad(
    master_key: &str,
    domain: &str,
    aad: &str,
    stored: &str,
) -> Result<String, ServerError> {
    let encoded = stored
        .strip_prefix(SMENC_PREFIX)
        .ok_or_else(ServerError::decryption_failed)?;
    let (nonce_b64, ct_b64) = encoded
        .split_once('.')
        .ok_or_else(ServerError::decryption_failed)?;
    if ct_b64.contains('.') {
        return Err(ServerError::decryption_failed());
    }

    let nonce_bytes = STANDARD_NO_PAD
        .decode(nonce_b64)
        .map_err(|_| ServerError::decryption_failed())?;
    if nonce_bytes.len() != 12 {
        return Err(ServerError::decryption_failed());
    }

    let ciphertext = STANDARD_NO_PAD
        .decode(ct_b64)
        .map_err(|_| ServerError::decryption_failed())?;

    let key_bytes = derive_aes_key(master_key, domain, true)?;
    let cipher =
        Aes256Gcm::new_from_slice(&*key_bytes).map_err(|_| ServerError::decryption_failed())?;

    let pt_bytes = Zeroizing::new(
        cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| ServerError::decryption_failed())?,
    );

    String::from_utf8(pt_bytes.to_vec()).map_err(|_| ServerError::decryption_failed())
}

// ============================================================================
// RFC 7519 HS256 JWT
// ============================================================================

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JwtHeader {
    alg: String,
    #[serde(default)]
    typ: Option<String>,
}

/// Claims payload embedded into SimMock Server HS256 JWTs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct JwtClaims {
    pub sub: Uuid,
    pub username: String,
    pub is_super_admin: bool,
    pub token_version: i32,
    pub iat: i64,
    pub exp: i64,
}

/// Issues an HS256 JWT signed with `jwt_secret` and valid for `ttl_secs`.
pub fn issue_jwt(
    jwt_secret: &str,
    sub: Uuid,
    username: &str,
    is_super_admin: bool,
    token_version: i32,
    ttl_secs: u64,
) -> Result<String, ServerError> {
    if ttl_secs == 0 {
        return Err(ServerError::crypto_error(
            "JWT 有效期必须大于 0",
            "JWT TTL must be greater than 0",
        ));
    }
    let now = Utc::now().timestamp();
    let ttl_i64 = i64::try_from(ttl_secs).map_err(|_| {
        ServerError::crypto_error(
            "JWT 有效期超出支持范围",
            "JWT TTL exceeds maximum supported range",
        )
    })?;
    let exp = now.checked_add(ttl_i64).ok_or_else(|| {
        ServerError::crypto_error(
            "JWT 过期时间溢出",
            "JWT expiration timestamp overflowed",
        )
    })?;
    let claims = JwtClaims {
        sub,
        username: username.to_string(),
        is_super_admin,
        token_version,
        iat: now,
        exp,
    };
    issue_jwt_from_claims(jwt_secret, &claims)
}

/// Issues an HS256 JWT from explicit [`JwtClaims`].
pub fn issue_jwt_from_claims(jwt_secret: &str, claims: &JwtClaims) -> Result<String, ServerError> {
    if jwt_secret.is_empty() {
        return Err(ServerError::crypto_error(
            "JWT 签名密钥不能为空",
            "JWT signing secret must not be empty",
        ));
    }

    let header = JwtHeader {
        alg: "HS256".to_string(),
        typ: Some("JWT".to_string()),
    };

    let header_json = serde_json::to_vec(&header).map_err(|_| {
        ServerError::crypto_error("JWT 头部序列化失败", "Failed to serialize JWT header")
    })?;
    let claims_json = serde_json::to_vec(claims).map_err(|_| {
        ServerError::crypto_error("JWT 载荷序列化失败", "Failed to serialize JWT claims")
    })?;

    let header_b64 = URL_SAFE_NO_PAD.encode(header_json);
    let claims_b64 = URL_SAFE_NO_PAD.encode(claims_json);
    let signing_input = format!("{header_b64}.{claims_b64}");

    let mut mac = <HmacSha256 as Mac>::new_from_slice(jwt_secret.as_bytes()).map_err(|_| {
        ServerError::crypto_error("JWT HMAC 初始化失败", "Failed to initialize JWT HMAC")
    })?;
    mac.update(signing_input.as_bytes());
    let sig_bytes = mac.finalize().into_bytes();
    let sig_b64 = URL_SAFE_NO_PAD.encode(sig_bytes);

    Ok(format!("{signing_input}.{sig_b64}"))
}

/// Verifies an HS256 JWT signature, algorithm header (`alg == "HS256"`), and expiration (`exp > now`).
pub fn verify_jwt(jwt_secret: &str, token: &str) -> Result<JwtClaims, ServerError> {
    if jwt_secret.is_empty() {
        return Err(ServerError::jwt_invalid());
    }

    let mut parts = token.split('.');
    let header_b64 = parts.next().ok_or_else(ServerError::jwt_invalid)?;
    let claims_b64 = parts.next().ok_or_else(ServerError::jwt_invalid)?;
    let sig_b64 = parts.next().ok_or_else(ServerError::jwt_invalid)?;
    if parts.next().is_some()
        || header_b64.is_empty()
        || claims_b64.is_empty()
        || sig_b64.is_empty()
    {
        return Err(ServerError::jwt_invalid());
    }

    let header_bytes = URL_SAFE_NO_PAD
        .decode(header_b64)
        .map_err(|_| ServerError::jwt_invalid())?;
    let header: JwtHeader =
        serde_json::from_slice(&header_bytes).map_err(|_| ServerError::jwt_invalid())?;

    if header.alg != "HS256" {
        return Err(ServerError::jwt_invalid());
    }
    if let Some(ref typ) = header.typ {
        if !typ.eq_ignore_ascii_case("JWT") {
            return Err(ServerError::jwt_invalid());
        }
    }

    let provided_sig = URL_SAFE_NO_PAD
        .decode(sig_b64)
        .map_err(|_| ServerError::jwt_invalid())?;
    if provided_sig.len() != 32 {
        return Err(ServerError::jwt_invalid());
    }

    let signing_input = format!("{header_b64}.{claims_b64}");
    let mut mac = <HmacSha256 as Mac>::new_from_slice(jwt_secret.as_bytes())
        .map_err(|_| ServerError::jwt_invalid())?;
    mac.update(signing_input.as_bytes());
    let expected_sig = mac.finalize().into_bytes();

    if !bool::from(expected_sig.as_slice().ct_eq(&provided_sig)) {
        return Err(ServerError::jwt_invalid());
    }

    let claims_bytes = URL_SAFE_NO_PAD
        .decode(claims_b64)
        .map_err(|_| ServerError::jwt_invalid())?;
    let claims: JwtClaims =
        serde_json::from_slice(&claims_bytes).map_err(|_| ServerError::jwt_invalid())?;

    let now = Utc::now().timestamp();
    if claims.exp <= now || claims.token_version < 0 {
        return Err(ServerError::jwt_invalid());
    }

    Ok(claims)
}

// ============================================================================
// Project Tokens (`smp_`) & Secret Scrubbing
// ============================================================================

/// Newly generated `smp_` project service token along with its storage prefix and SHA-256 hash.
#[derive(Clone, PartialEq, Eq)]
pub struct GeneratedProjectToken {
    pub plaintext: String,
    pub prefix: String,
    pub token_hash: String,
}

impl fmt::Debug for GeneratedProjectToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedProjectToken")
            .field("plaintext", &"[REDACTED]")
            .field("prefix", &self.prefix)
            .field("token_hash", &"[REDACTED]")
            .finish()
    }
}

/// Computes the lowercase 64-char SHA-256 hex digest of a token.
#[must_use]
pub fn hash_token_sha256(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

/// Generates a high-entropy 32-byte `smp_` project token, its 12-char display prefix, and SHA-256 hash.
#[must_use]
pub fn generate_project_token() -> GeneratedProjectToken {
    let mut entropy = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *entropy);
    let body = URL_SAFE_NO_PAD.encode(*entropy);
    let plaintext = format!("{PROJECT_TOKEN_PREFIX}{body}");
    let prefix: String = plaintext.chars().take(12).collect();
    let token_hash = hash_token_sha256(&plaintext);

    GeneratedProjectToken {
        plaintext,
        prefix,
        token_hash,
    }
}

/// Newly generated revocable `smu_` user token along with its storage prefix and SHA-256 hash.
#[derive(Clone, PartialEq, Eq)]
pub struct GeneratedUserToken {
    pub plaintext: String,
    pub prefix: String,
    pub token_hash: String,
}

impl fmt::Debug for GeneratedUserToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedUserToken")
            .field("plaintext", &"[REDACTED]")
            .field("prefix", &self.prefix)
            .field("token_hash", &"[REDACTED]")
            .finish()
    }
}

/// Generates a high-entropy 32-byte `smu_` user token, its 12-char display prefix, and SHA-256 hash.
#[must_use]
pub fn generate_user_token() -> GeneratedUserToken {
    let mut entropy = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *entropy);
    let body = URL_SAFE_NO_PAD.encode(*entropy);
    let plaintext = format!("{USER_TOKEN_PREFIX}{body}");
    let prefix: String = plaintext.chars().take(12).collect();
    let token_hash = hash_token_sha256(&plaintext);

    GeneratedUserToken {
        plaintext,
        prefix,
        token_hash,
    }
}

/// Newly generated single-use PKCE desktop authorization code and its SHA-256 hash.
#[derive(Clone, PartialEq, Eq)]
pub struct GeneratedDesktopAuthCode {
    pub plaintext: String,
    pub code_hash: String,
}

impl fmt::Debug for GeneratedDesktopAuthCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedDesktopAuthCode")
            .field("plaintext", &"[REDACTED]")
            .field("code_hash", &"[REDACTED]")
            .finish()
    }
}

/// Generates a high-entropy 32-byte single-use desktop authorization code and its SHA-256 hash.
#[must_use]
pub fn generate_desktop_auth_code() -> GeneratedDesktopAuthCode {
    let mut entropy = Zeroizing::new([0u8; 32]);
    OsRng.fill_bytes(&mut *entropy);
    let plaintext = URL_SAFE_NO_PAD.encode(*entropy);
    let code_hash = hash_token_sha256(&plaintext);

    GeneratedDesktopAuthCode {
        plaintext,
        code_hash,
    }
}

/// Computes the RFC 7636 S256 PKCE code challenge (unpadded base64url of SHA-256 digest).
#[must_use]
pub fn pkce_s256_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Verifies a PKCE `code_verifier` against a stored `S256` challenge in constant time.
#[must_use]
pub fn verify_pkce_s256(verifier: &str, expected_challenge: &str) -> bool {
    let computed = pkce_s256_challenge(verifier);
    constant_time_eq_str(&computed, expected_challenge)
}

/// Constant-time UTF-8 string equality check using `subtle::ConstantTimeEq`.
#[must_use]
pub fn constant_time_eq_str(a: &str, b: &str) -> bool {
    bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}

fn smu_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bsmu_[A-Za-z0-9_-]{12,}").ok())
        .as_ref()
}

fn bearer_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+").ok())
        .as_ref()
}

fn smp_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\bsmp_[A-Za-z0-9_-]{12,}").ok())
        .as_ref()
}

fn smenc_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"smenc:[A-Za-z0-9+/=_-]+(?:\.[A-Za-z0-9+/=_-]+)?").ok())
        .as_ref()
}

fn jwt_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\beyJ[A-Za-z0-9_-]{6,}\.eyJ[A-Za-z0-9_-]{6,}\.[A-Za-z0-9_-]{6,}").ok())
        .as_ref()
}

fn url_password_regex() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([a-zA-Z][a-zA-Z0-9+.-]*://[^:\s/@]+:)([^@\s]+)(@)").ok())
        .as_ref()
}

/// Redacts Bearer tokens, `smp_` tokens, `smenc:` ciphertexts, JWTs, and URL passwords from text.
#[must_use]
pub fn scrub_secrets(input: &str) -> String {
    let mut out = input.to_string();
    if let Some(re) = bearer_regex() {
        out = re.replace_all(&out, "Bearer [REDACTED]").into_owned();
    }
    if let Some(re) = smp_regex() {
        out = re.replace_all(&out, "smp_[REDACTED]").into_owned();
    }
    if let Some(re) = smu_regex() {
        out = re.replace_all(&out, "smu_[REDACTED]").into_owned();
    }
    if let Some(re) = smenc_regex() {
        out = re.replace_all(&out, "smenc:[REDACTED]").into_owned();
    }
    if let Some(re) = jwt_regex() {
        out = re.replace_all(&out, "[REDACTED_JWT]").into_owned();
    }
    if let Some(re) = url_password_regex() {
        out = re.replace_all(&out, "${1}***${3}").into_owned();
    }
    out
}

fn is_safe_metadata_key(lower_key: &str) -> bool {
    matches!(
        lower_key,
        "token_prefix"
            | "token_id"
            | "token_version"
            | "token_type"
            | "tokenprefix"
            | "tokenid"
            | "tokenversion"
            | "tokentype"
            | "is_secret"
            | "has_secret"
            | "secret_keys"
            | "dropped_secret_keys"
            | "has_value"
            | "secret_slot"
            | "must_change_password"
    )
}

fn is_sensitive_json_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if is_safe_metadata_key(&lower) {
        return false;
    }
    lower.contains("password")
        || lower.contains("passwd")
        || lower.contains("passphrase")
        || lower.contains("secret")
        || lower.contains("ciphertext")
        || lower.contains("api_key")
        || lower.contains("api-key")
        || lower == "apikey"
        || lower.contains("private_key")
        || lower.contains("privatekey")
        || lower.contains("master_key")
        || lower.contains("encryption_key")
        || lower.contains("signing_key")
        || lower.contains("access_key")
        || lower == "cookie"
        || lower == "set-cookie"
        || lower == "set_cookie"
        || lower == "token"
        || lower.ends_with("_token")
        || lower.ends_with("-token")
        || lower.ends_with("token")
        || lower == "token_hash"
        || lower == "token_value"
        || lower == "authorization"
        || lower == "credential"
        || lower == "credentials"
        || lower.contains("code_verifier")
        || lower == "auth_code"
}

/// Recursively redacts sensitive keys and embedded secret patterns inside a JSON value.
#[must_use]
pub fn scrub_json_secrets(value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => value.clone(),
        Value::String(s) => Value::String(scrub_secrets(s)),
        Value::Array(items) => Value::Array(items.iter().map(scrub_json_secrets).collect()),
        Value::Object(map) => {
            let mut sanitized = Map::with_capacity(map.len());
            for (k, v) in map {
                if is_sensitive_json_key(k) {
                    let replacement = if v.is_null() {
                        Value::Null
                    } else {
                        Value::String("[REDACTED]".to_string())
                    };
                    sanitized.insert(k.clone(), replacement);
                } else {
                    sanitized.insert(k.clone(), scrub_json_secrets(v));
                }
            }
            Value::Object(sanitized)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn argon2id_matches_rfc_9106_section_5_3_official_test_vector() {
        let password = [0x01u8; 32];
        let salt = [0x02u8; 16];
        let secret = [0x03u8; 8];
        let ad = [0x04u8; 12];

        let tag = argon2id_raw(&password, &salt, &secret, &ad, 32, 3, 4, 32)
            .expect("RFC 9106 §5.3 test vector must succeed");

        assert_eq!(
            hex::encode(&*tag),
            "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659"
        );
    }

    #[test]
    fn password_hash_and_verify_roundtrip_and_tamper_rejection() {
        let phc = hash_password("CorrectHorseBatteryStaple!2026").expect("hash password");
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));

        assert!(verify_password("CorrectHorseBatteryStaple!2026", &phc).expect("verify right"));
        assert!(!verify_password("WrongPassword!2026", &phc).expect("verify wrong"));

        // Tamper first character of digest (avoids non-canonical trailing base64 bits)
        let (phc_prefix, digest_b64) = phc.rsplit_once('$').expect("phc parts");
        let mut digest_chars: Vec<char> = digest_b64.chars().collect();
        digest_chars[0] = if digest_chars[0] == 'A' { 'B' } else { 'A' };
        let tampered = format!(
            "{phc_prefix}${}",
            digest_chars.into_iter().collect::<String>()
        );
        assert!(!verify_password("CorrectHorseBatteryStaple!2026", &tampered).expect("tamper false"));

        // Malformed PHC structure must fail
        assert!(verify_password("CorrectHorseBatteryStaple!2026", "$argon2i$v=19$m=16,t=2,p=1$aa$bb").is_err());
        assert!(verify_password("CorrectHorseBatteryStaple!2026", "not-a-phc").is_err());

        // Security hardening: verify_password rejects DoS-scale or invalid PHC parameters
        let dummy_salt = STANDARD_NO_PAD.encode([0x01u8; 16]);
        let dummy_tag = STANDARD_NO_PAD.encode([0x02u8; 32]);
        for bad_phc in [
            format!("$argon2id$v=19$m=16,t=2,p=0${dummy_salt}${dummy_tag}"),
            format!("$argon2id$v=19$m=16,t=0,p=1${dummy_salt}${dummy_tag}"),
            format!("$argon2id$v=19$m=15,t=2,p=2${dummy_salt}${dummy_tag}"), // m < 8*p
            format!("$argon2id$v=19$m=1048576,t=2,p=1${dummy_salt}${dummy_tag}"), // m > 256 MiB
            format!("$argon2id$v=19$m=16,t=17,p=1${dummy_salt}${dummy_tag}"), // t > MAX
            format!("$argon2id$v=19$m=128,t=2,p=17${dummy_salt}${dummy_tag}"), // p > MAX
            format!("$argon2id$v=19$m=16,t=2,p=1${}${dummy_tag}", STANDARD_NO_PAD.encode([1u8; 4])), // salt < 8
            format!("$argon2id$v=19$m=16,t=2,p=1${}${dummy_tag}", STANDARD_NO_PAD.encode([1u8; 65])), // salt > 64
            format!("$argon2id$v=19$m=16,t=2,p=1${dummy_salt}${}", STANDARD_NO_PAD.encode([2u8; 8])), // tag < 16
        ] {
            assert!(
                verify_password("pass", &bad_phc).is_err(),
                "expected rejection for {bad_phc}"
            );
        }
        let oversized = format!("$argon2id$v=19$m=16,t=2,p=1${dummy_salt}${}", "A".repeat(520));
        assert!(verify_password("pass", &oversized).is_err());
    }

    #[test]
    fn aes_gcm_aad_roundtrip_tamper_and_cross_context_replay() {
        let master_key = "test-master-key-32-bytes-minimum!";
        let ct = encrypt_with_aad(
            master_key,
            "system_settings",
            "simmock_system_settings:global:openai_key",
            "sk-live-secret-999",
        )
        .expect("encrypt");
        assert!(ct.starts_with(SMENC_PREFIX));

        let pt = decrypt_with_aad(
            master_key,
            "system_settings",
            "simmock_system_settings:global:openai_key",
            &ct,
        )
        .expect("decrypt");
        assert_eq!(pt, "sk-live-secret-999");

        // Wrong AAD (cross-context replay)
        let err_aad = decrypt_with_aad(
            master_key,
            "system_settings",
            "simmock_system_settings:global:other_key",
            &ct,
        )
        .expect_err("AAD mismatch must fail");
        assert_eq!(err_aad.code, "server.decryption_failed");

        // Wrong domain
        let err_domain = decrypt_with_aad(
            master_key,
            "environments",
            "simmock_system_settings:global:openai_key",
            &ct,
        )
        .expect_err("domain mismatch must fail");
        assert_eq!(err_domain.code, "server.decryption_failed");

        // Tamper first ciphertext byte (exercises AES-GCM tag check)
        let (ct_prefix, ct_body) = ct.rsplit_once('.').expect("smenc parts");
        let mut ct_chars: Vec<char> = ct_body.chars().collect();
        ct_chars[0] = if ct_chars[0] == 'A' { 'B' } else { 'A' };
        let tampered = format!("{ct_prefix}.{}", ct_chars.into_iter().collect::<String>());
        let err_tamper = decrypt_with_aad(
            master_key,
            "system_settings",
            "simmock_system_settings:global:openai_key",
            &tampered,
        )
        .expect_err("tampered ciphertext must fail");
        assert_eq!(err_tamper.code, "server.decryption_failed");

        // Missing prefix
        assert_eq!(
            decrypt_with_aad(master_key, "system_settings", "aad", "plain:abc.def")
                .unwrap_err()
                .code,
            "server.decryption_failed"
        );

        // Extra dot suffix and non-12-byte nonce must fail
        assert_eq!(
            decrypt_with_aad(master_key, "system_settings", "aad", &format!("{ct}.extra"))
                .unwrap_err()
                .code,
            "server.decryption_failed"
        );
        let bad_nonce = STANDARD_NO_PAD.encode([0u8; 8]);
        let dummy_ct = STANDARD_NO_PAD.encode([0u8; 32]);
        assert_eq!(
            decrypt_with_aad(master_key, "system_settings", "aad", &format!("smenc:{bad_nonce}.{dummy_ct}"))
                .unwrap_err()
                .code,
            "server.decryption_failed"
        );
    }

    #[test]
    fn jwt_hs256_valid_alg_none_tamper_and_expiry() {
        let secret = "super-secret-jwt-signing-key";
        let uid = Uuid::new_v4();
        let token = issue_jwt(secret, uid, "alice", true, 3, 3600).expect("issue jwt");
        let claims = verify_jwt(secret, &token).expect("verify jwt");
        assert_eq!(claims.sub, uid);
        assert_eq!(claims.username, "alice");
        assert!(claims.is_super_admin);
        assert_eq!(claims.token_version, 3);

        // Reject alg: none attack
        let parts: Vec<&str> = token.split('.').collect();
        let none_header = URL_SAFE_NO_PAD.encode(br#"{"alg":"none","typ":"JWT"}"#);
        let alg_none_unsigned = format!("{none_header}.{}.", parts[1]);
        assert_eq!(
            verify_jwt(secret, &alg_none_unsigned).unwrap_err().code,
            "server.jwt_invalid"
        );
        let alg_none_with_sig = format!("{none_header}.{}.{}", parts[1], parts[2]);
        assert_eq!(
            verify_jwt(secret, &alg_none_with_sig).unwrap_err().code,
            "server.jwt_invalid"
        );

        // Reject expired token
        let now = Utc::now().timestamp();
        let expired = issue_jwt_from_claims(
            secret,
            &JwtClaims {
                sub: uid,
                username: "alice".to_string(),
                is_super_admin: false,
                token_version: 0,
                iat: now - 120,
                exp: now - 1,
            },
        )
        .expect("issue expired");
        assert_eq!(
            verify_jwt(secret, &expired).unwrap_err().code,
            "server.jwt_invalid"
        );

        // Reject wrong secret
        assert_eq!(
            verify_jwt("wrong-secret", &token).unwrap_err().code,
            "server.jwt_invalid"
        );

        // Reject padded base64 signature, non-JWT typ, negative token_version, and overflowing ttl
        assert_eq!(
            verify_jwt(secret, &format!("{token}==")).unwrap_err().code,
            "server.jwt_invalid"
        );
        let bad_typ_hdr = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWE"}"#);
        let bad_typ = format!("{bad_typ_hdr}.{}.{}", parts[1], parts[2]);
        assert_eq!(
            verify_jwt(secret, &bad_typ).unwrap_err().code,
            "server.jwt_invalid"
        );
        let neg_ver = issue_jwt_from_claims(
            secret,
            &JwtClaims {
                sub: uid,
                username: "alice".to_string(),
                is_super_admin: false,
                token_version: -1,
                iat: now,
                exp: now + 3600,
            },
        )
        .expect("issue neg ver");
        assert_eq!(
            verify_jwt(secret, &neg_ver).unwrap_err().code,
            "server.jwt_invalid"
        );
        assert_eq!(
            issue_jwt(secret, uid, "alice", false, 0, u64::MAX)
                .unwrap_err()
                .code,
            "server.crypto_error"
        );
    }

    #[test]
    fn project_token_and_secret_scrubbing() {
        let generated = generate_project_token();
        assert!(generated.plaintext.starts_with("smp_"));
        assert_eq!(generated.prefix.len(), 12);
        assert!(generated.plaintext.starts_with(&generated.prefix));
        assert_eq!(generated.token_hash.len(), 64);
        assert_eq!(
            generated.token_hash,
            hash_token_sha256(&generated.plaintext)
        );
        let dbg = format!("{generated:?}");
        assert!(!dbg.contains(&generated.plaintext));
        assert!(!dbg.contains(&generated.token_hash));
        assert!(dbg.contains(&generated.prefix));

        let jwt = issue_jwt("jwt-secret", Uuid::new_v4(), "bob", false, 0, 60).expect("jwt");
        let raw_log = format!(
            "Authorization: Bearer {} token={} enc=smenc:aaaa.bbbb db=postgres://u:pw123@127.0.0.1:5432/db jwt={}",
            generated.plaintext, generated.plaintext, jwt
        );
        let scrubbed = scrub_secrets(&raw_log);
        assert!(!scrubbed.contains(&generated.plaintext));
        assert!(!scrubbed.contains("pw123"));
        assert!(!scrubbed.contains("aaaa.bbbb"));
        assert!(!scrubbed.contains(&jwt));

        let payload = json!({
            "username": "bob",
            "password": "my-secret-password",
            "new_password": "new-password-123",
            "api_key": "sk-test-123",
            "x-api-key": "xk-test-456",
            "accessToken": "tok-camels",
            "refreshToken": "ref-camels",
            "master_key": "mk-123",
            "passphrase": "phrase-xyz",
            "set-cookie": "session=abc",
            "token_prefix": generated.prefix,
            "token_version": 2,
            "is_secret": true,
            "has_secret": true,
            "secret_keys": ["API_TOKEN", format!("Bearer {}", generated.plaintext)],
            "nested": {
                "auth_header": format!("Bearer {}", generated.plaintext),
                "ciphertext": "smenc:abc.xyz",
                "token_prefix": generated.plaintext
            }
        });
        let scrubbed_json = scrub_json_secrets(&payload);
        assert_eq!(scrubbed_json["password"], "[REDACTED]");
        assert_eq!(scrubbed_json["new_password"], "[REDACTED]");
        assert_eq!(scrubbed_json["api_key"], "[REDACTED]");
        assert_eq!(scrubbed_json["x-api-key"], "[REDACTED]");
        assert_eq!(scrubbed_json["accessToken"], "[REDACTED]");
        assert_eq!(scrubbed_json["refreshToken"], "[REDACTED]");
        assert_eq!(scrubbed_json["master_key"], "[REDACTED]");
        assert_eq!(scrubbed_json["passphrase"], "[REDACTED]");
        assert_eq!(scrubbed_json["set-cookie"], "[REDACTED]");
        assert_eq!(scrubbed_json["token_prefix"], generated.prefix);
        assert_eq!(scrubbed_json["token_version"], 2);
        assert_eq!(scrubbed_json["is_secret"], true);
        assert_eq!(scrubbed_json["has_secret"], true);
        assert_eq!(scrubbed_json["secret_keys"][0], "API_TOKEN");
        assert!(
            !scrubbed_json["secret_keys"][1]
                .as_str()
                .expect("string")
                .contains(&generated.plaintext)
        );
        assert_eq!(scrubbed_json["nested"]["ciphertext"], "[REDACTED]");
        assert_eq!(scrubbed_json["nested"]["token_prefix"], "smp_[REDACTED]");
        assert!(
            !scrubbed_json["nested"]["auth_header"]
                .as_str()
                .expect("string")
                .contains(&generated.plaintext)
        );
    }
}
