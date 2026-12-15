// Copyright 2026 - Nym Technologies SA <contact@nymtech.net>
// SPDX-License-Identifier: Apache-2.0

//! The chunking stage of the LP data plane, in both directions: a message is padded to whole
//! fragments and split on the way out, and reassembled and unpadded on the way in.
//!
//! A temporary step that is due to be replaced. This is the one place on the LP path that splits,
//! pads and reassembles, and everything else asks [`single_chunk_capacity`] for sizes; the forward
//! routing security still reads each chunk as a fragment, for its route seed and monitoring. A
//! client and a service provider share it, so the two cannot drift apart.

use crate::client::lp::data::handler::error::LpDataHandlerError;
use crate::client::lp::data::handler::pipeline::outbound::LpOutboundOptions;
use nym_lp_data::PipelinePayload;
use nym_sphinx::chunking::fragment::{Fragment, unlinked_fragment_payload_max_len};
use nym_sphinx::chunking::reconstruction::MessageReconstructor;
use nym_sphinx::chunking::{MIN_PADDING_OVERHEAD, number_of_required_fragments, split_into_sets};
use rand::Rng;
use std::sync::Mutex;
use std::time::Instant;

/// Where a message ends and its padding of zeros begins.
const PADDING_MARKER: u8 = 1;

/// The largest message [`split`] returns as one chunk of `chunk_size` bytes.
pub fn single_chunk_capacity(chunk_size: usize) -> usize {
    unlinked_fragment_payload_max_len(chunk_size) - MIN_PADDING_OVERHEAD
}

/// Split `input`'s message into chunks of `chunk_size` bytes, each carrying the input's options and
/// destination and stamped with `timestamp`.
pub fn chunked<R: Rng>(
    rng: &mut R,
    input: PipelinePayload<LpOutboundOptions>,
    chunk_size: usize,
    timestamp: Instant,
) -> Vec<PipelinePayload<LpOutboundOptions>> {
    split(rng, input.data.data, chunk_size)
        .into_iter()
        .map(|chunk| PipelinePayload::new(timestamp, chunk, input.options.clone(), input.dst))
        .collect()
}

/// Pad `message` to whole fragments and split it into chunks of `chunk_size` bytes.
pub(crate) fn split<R: Rng>(rng: &mut R, mut message: Vec<u8>, chunk_size: usize) -> Vec<Vec<u8>> {
    let (_, space_left) =
        number_of_required_fragments(message.len() + MIN_PADDING_OVERHEAD, chunk_size);
    message.push(PADDING_MARKER);
    message.resize(message.len() + space_left, 0);

    split_into_sets(rng, &message, chunk_size)
        .into_iter()
        .flatten()
        .map(Fragment::into_bytes)
        .collect()
}

/// Take one chunk; the message it completes, if any, with its padding removed.
///
/// `Ok(None)` means the message is still missing chunks. Whichever caller supplies the last one
/// is the one handed the result, which is what lets several workers share one reconstructor.
pub(crate) fn reassemble(
    reconstructor: &Mutex<MessageReconstructor>,
    chunk: &[u8],
) -> Result<Option<Vec<u8>>, LpDataHandlerError> {
    let fragment = Fragment::try_from_bytes(chunk)
        .map_err(|source| LpDataHandlerError::other(format!("malformed fragment: {source}")))?;

    let reconstructed = {
        // SAFETY: the only things held across this lock are a map insert and a map sweep; nothing
        // here can panic while holding it, so it cannot be poisoned by our own code
        #[expect(clippy::unwrap_used)]
        let mut reconstructor = reconstructor.lock().unwrap();
        let reconstructed = reconstructor.insert_new_fragment(fragment);

        // Stopgap: without it, a message that lost a fragment is held forever. This walks every
        // buffered message on every fragment, under the lock all workers share.
        // This is temporary until we decide the shape we want for our messages. Either this step will be gone or LP-optimized
        reconstructor.cleanup_stale_buffers();
        reconstructed
    };
    let Some((padded, _)) = reconstructed else {
        return Ok(None);
    };

    unpad(padded).map(Some)
}

/// Cut a reassembled message at its padding marker.
fn unpad(mut padded: Vec<u8>) -> Result<Vec<u8>, LpDataHandlerError> {
    let Some(marker) = padded.iter().rposition(|byte| *byte == PADDING_MARKER) else {
        return Err(LpDataHandlerError::other(
            "a reassembled message has no padding marker",
        ));
    };
    padded.truncate(marker);
    Ok(padded)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nym_test_utils::helpers::deterministic_rng;

    /// Any size a fragment fits in: padding does not depend on it.
    const CHUNK_SIZE: usize = 100;

    fn split_and_reassemble(message: Vec<u8>) -> Vec<u8> {
        let reconstructor = Mutex::new(MessageReconstructor::new());
        split(&mut deterministic_rng(), message, CHUNK_SIZE)
            .iter()
            .find_map(|chunk| reassemble(&reconstructor, chunk).unwrap())
            .expect("every chunk was handed over, yet no message came out")
    }

    #[test]
    fn padding_is_removed_exactly_from_a_message_ending_in_zeros_or_the_marker() {
        let messages = [
            vec![7, 0, 0],
            vec![7, PADDING_MARKER],
            vec![PADDING_MARKER; 3],
            // fills its chunk, so no zeros follow the marker
            vec![0; single_chunk_capacity(CHUNK_SIZE)],
        ];
        for message in messages {
            assert_eq!(message, split_and_reassemble(message.clone()));
        }
    }
}
