# lp-reply-surbs Specification

## Purpose
What a reply SURB on the Lewes Protocol (LP) data path is and what travels: the SURB as Alice builds it and as Bob receives it, batches, the LP message types, the frame every sphinx payload is and its kinds, the status and the layout of a reply packet, the one chunk size, and the binding of a SURB to an epoch with the overlap both sides share. Alice's side is `lp-reply-surb-supply`, Bob's is `lp-reply-surb-store`.
## Requirements
### Requirement: NYM-REQ-00624 — A reply SURB on LP is a single-seed SURB that ends at its creator

Two roles are used in this spec and in `lp-reply-surb-supply` and `lp-reply-surb-store`. Alice is the anonymous client that builds reply SURBs and reads the replies. Bob holds her SURBs and spends one per reply packet; he is a service provider or another LP client, and he MUST be assumed capable of malice.

Alice SHALL build every reply SURB as a single-seed SURB of sphinx version 260, over a route of three mixes, the egress gateway she is reached through, and herself as the final hop (her egress gateway alone in front of her when her client has mix hops disabled, as for her forward packets). Each SURB MUST carry a non-zero identifier drawn at random for that SURB, and Alice MUST keep the recovery material the construction returns (the identifier and one payload key seed per hop). The recovery material MUST NOT leave her client.

Single-seed SURBs are used because the classic kind hands every hop's payload key seed to Bob, which lets him precompute the payload at every hop. With one seed he adds a single layer, every hop removes one, and only the holder of the recovery material can undo them.

#### Scenario: A SURB's route ends at the client that built it
- **WHEN** Alice builds a reply SURB
- **THEN** its route is one mix of each layer, her egress gateway, and her own client as the final hop

#### Scenario: Each SURB has its own non-zero identifier
- **WHEN** Alice builds two reply SURBs
- **THEN** each carries a non-zero identifier and the two identifiers differ

#### Scenario: Only the creator reads a reply
- **WHEN** a reply built with a SURB reaches Alice
- **THEN** she recovers its plaintext with the recovery material she kept for that SURB's identifier

#### Scenario: A tampered reply is rejected
- **WHEN** the payload of a reply was altered on the way
- **THEN** recovering the plaintext fails and the packet is dropped

### Requirement: NYM-REQ-00625 — A SURB is handed over as its header, one seed and the first hop's node id

What Alice sends for each SURB SHALL be exactly the sphinx header, the single payload key seed and the node id of the route's first hop: 368 bytes for a five-hop route. The sphinx first-hop address MUST NOT be sent, because an LP entry gateway forwards by node id. There is no separate reply encryption key and no digest prefix on a reply: the seed protects the payload and the header's identifier tells Alice which SURB was used.

Both sides SHALL store seeds and derive payload keys only when a SURB is used.

Bob SHALL build a reply as a sphinx packet made of the stored header and a payload encapsulated with the stored seed, and SHALL name the stored node id as the hop his gateway forwards it to.

#### Scenario: What Bob receives for a SURB
- **WHEN** Bob decodes a SURB from a batch
- **THEN** he holds a sphinx header, one payload key seed and a node id, and nothing else

#### Scenario: A reply is forwarded by node id
- **WHEN** Bob sends a reply with a SURB
- **THEN** the frame carrying it names the SURB's stored node id as the next hop

### Requirement: NYM-REQ-00626 — SURBs travel in batches that fill one sphinx packet and name their epoch

SURBs SHALL be sent in batches. A batch carries the epoch id and the key rotation id of the topology snapshot its SURBs were built from, a batch number, and the SURBs. Alice MUST build all SURBs of a batch from one topology snapshot, so that a batch never mixes epochs. Batch numbers MUST increase with every batch she issues in a conversation.

By default a batch SHALL hold as many SURBs as fit one sphinx packet, a number computed when the client starts from the room its outbound pipeline reports for the content of a batch's frame, and not written as a constant: 6 at the standard MTU. Larger amounts MUST be sent as several batches. The size is not a setting.

A batch SHALL travel as a payload frame of its own kind, one frame in one packet, carrying her sender tag so that Bob can file it, and MUST NOT be attached to a data message. A batch MUST NOT be chunked, and it MUST NOT pass the reliability stage on either side: Alice's pipeline takes it in behind that stage, and Bob files it as soon as he has read its kind.

One batch per packet because LP does not retransmit: a batch spread over several packets is lost whole when any one of them is. Outside reliability because a batch already survives loss, a lost one being replaced from the next status, and because a Bob with no SURBs cannot acknowledge anything, so a batch waiting behind an unacknowledged window would wait for good.

#### Scenario: A default batch fits one packet
- **WHEN** Alice builds a batch of the default size
- **THEN** the frame carrying it fits a single packet, and a batch with one more SURB would not fit

#### Scenario: A batch carries her tag
- **WHEN** Alice sends a batch
- **THEN** the frame Bob reads carries her sender tag for that conversation in front of the SURBs

#### Scenario: A batch names one epoch
- **WHEN** Alice's topology moves to a new epoch while she is issuing
- **THEN** every batch carries the epoch id and key rotation id of the snapshot all of its SURBs were built from

#### Scenario: Batch numbers increase
- **WHEN** Alice issues three batches in a conversation
- **THEN** each carries a higher batch number than the one before

#### Scenario: A batch does not wait for reliability or reassembly
- **WHEN** a batch arrives at Bob
- **THEN** its SURBs are filed before the reliability stage or reassembly sees the packet

### Requirement: NYM-REQ-00627 — LP has its own message types, and a reply is plain data

On the LP path a message SHALL be one of two types: plain data, or Alice's data, carrying her sender tag. The types MUST encode themselves, with no version byte and no flag bits. A message travels as its own bytes and MUST NOT be wrapped in a classic message. It is encoded before the chunking stage and decoded after reassembly; how that stage splits, frames and pads the bytes is not part of the message format, and nothing outside the stage MUST depend on it. A batch is not a message: it is a kind of payload frame. The classic message formats (`NymMessage`, `RepliableMessageContent`, `ReplyMessageContent`) MUST NOT change.

A reply that Bob sends with a SURB SHALL be plain data. It carries no sender tag, because Alice finds the conversation from the SURB's identifier, and his status is not part of the message.

A received message that is neither of the two types MUST be dropped.

#### Scenario: Alice's data carries her tag
- **WHEN** Alice sends data in a conversation
- **THEN** the message Bob decodes carries her sender tag for that conversation and the data

#### Scenario: A reply is plain data
- **WHEN** Bob replies to a sender tag
- **THEN** the message Alice reassembles is plain data

#### Scenario: An unknown message is dropped
- **WHEN** a reassembled message is neither of the two types
- **THEN** it is dropped and nothing is delivered

### Requirement: NYM-REQ-00628 — Every sphinx payload is an LP frame that names its kind

What a sphinx packet carries on the LP path SHALL be one LP frame: the 16-byte LP frame header, a kind and 14 attribute bytes, in front of the content. The kind SHALL be one of three: data, the content of a packet to a recipient; reply data, the content of a packet to a sender tag, with Bob's status in its attributes; or a batch. The three take numbers of their own among the kinds of LP frames, apart from those of the frames a link carries.

The header SHALL be written by the payload framing stage of the outbound pipeline, which sits behind the reliability stage and in front of the obfuscation stage, for every packet that leaves it: data for a packet to a recipient, reply data for a packet to a sender tag, a batch for a batch. The routing security stage MUST wrap what it is handed as bytes, for a recipient or with the SURB taken for the packet, and MUST NOT read or write anything in them.

On arrival the kind SHALL be read as soon as the sphinx layer has been removed, and MUST be checked against the way the packet came: on a SURB only reply data is accepted, and reply data that did not arrive on a SURB MUST be dropped. A payload whose kind is none of the three MUST be dropped, and a frame a link carries MUST NOT be accepted with one of the three kinds. A batch is filed and goes no further; the content of data and of reply data goes on to the reliability stage and reassembly.

A whole header is used where one byte would name the kind, so that the status and a batch's fields have a place outside the content, and so that a later kind, such as a control message, is one more number.

#### Scenario: A packet to a recipient is framed as data
- **WHEN** a message is sent to a recipient
- **THEN** the payload of each of its packets is a frame of the data kind

#### Scenario: A reply is framed as reply data
- **WHEN** Bob replies to a sender tag
- **THEN** the payload of each of the reply's packets is a frame of the reply data kind, with his status in its attributes

#### Scenario: A batch cannot arrive on a SURB
- **WHEN** a packet built with one of Alice's SURBs carries a frame of the batch kind
- **THEN** it is dropped and no SURB is filed

#### Scenario: Reply data off a SURB is dropped
- **WHEN** a forward packet carries a frame of the reply data kind
- **THEN** it is dropped and no status is applied

#### Scenario: A link cannot deliver a bare batch
- **WHEN** a gateway hands a client a frame of the batch kind that is not inside a sphinx packet
- **THEN** it is refused and no SURB is filed

#### Scenario: An unknown kind is dropped
- **WHEN** a sphinx payload names a kind that is none of the three
- **THEN** it is dropped and nothing is delivered

### Requirement: NYM-REQ-00629 — The classic-shaped calls work on an LP client

A client is either classic or LP for its lifetime. An LP client SHALL be able to send plain data to a recipient, send data in the conversation with a recipient, and send data to a sender tag. What it receives SHALL be data together with the sender tag it carried, if any: a sender tag for data from an Alice, and none for a reply or for plain data.

The SDK's classic-shaped calls MUST work on an LP client: a regular message is plain data; an anonymous message is data in the conversation with its recipient, and its `reply_surbs` is ignored, since the opener is not set by the caller; a reply message is data to a sender tag; a premade packet is refused. A received message carries the sender tag for data from an Alice and no sender for a reply or plain data.

#### Scenario: Bob's application learns the sender tag
- **WHEN** Alice sends data in a conversation
- **THEN** Bob's application receives the data together with her sender tag

#### Scenario: A reply has no sender
- **WHEN** Bob replies and Alice's application reads the message
- **THEN** it receives the data with no sender tag

#### Scenario: reply_surbs does not change the opener
- **WHEN** an anonymous message with `reply_surbs` 60 opens a conversation on LP
- **THEN** the opener is the default 3 batches

### Requirement: NYM-REQ-00630 — Every reply packet carries Bob's status, written when its SURB is taken

Every reply packet SHALL carry Bob's status in the attributes of its payload frame: how many SURBs he holds for the tag once this one is taken, how many more he wants, and the highest batch number he has received in the conversation. The status MUST be written at the moment the SURB for that packet is taken, by the payload framing stage, and MUST NOT be fixed when the message is built or chunked. It is not part of the reply message. Bob sends no status without data.

Alice SHALL read the status as soon as she has recovered a reply's plaintext, before the reliability stage or reassembly sees its content, so that a reply whose message never completes still delivers its status.

A status fixed before the packet waits for a SURB would be as old as the wait: Alice would count the SURBs Bob spent meanwhile as still travelling to him, and a download with packets queued at Bob would lose its supply.

The SURB is taken in front of the obfuscation stage. A status MAY therefore be older by the time its reply spends in that stage, and two replies MAY leave in the other order than their statuses were written. Alice applies every status as it arrives (`lp-reply-surb-supply`).

#### Scenario: A packet that waited carries current numbers
- **WHEN** a reply packet waits for a SURB while two batches arrive and are spent on packets ahead of it, and is then sent
- **THEN** its status reports the highest batch number Bob has received at that moment and what he holds then

#### Scenario: Every packet of a multi-packet reply carries a status
- **WHEN** Bob sends a reply of three chunks
- **THEN** each of the three packets carries its own status

#### Scenario: A status is read from an incomplete message
- **WHEN** one of a reply's three packets is lost
- **THEN** Alice has read and applied the status of each of the two that arrived

### Requirement: NYM-REQ-00631 — Every packet's payload is the same size, and every size comes from one source

The chunk size of a message SHALL be the frame budget less what each later stage adds: the routing security overhead, the header of the payload frame and the reliability overhead. Each stage SHALL report the bytes it adds itself. The chunk size MUST NOT depend on the message's destination: a message to a recipient and one to a sender tag are split into chunks of the same size, 2391 bytes at the standard MTU. How much of a chunk is left for the message itself is the chunking stage's own business, and MUST NOT be derived elsewhere from that stage's framing. The sphinx payload of a reply packet, and of a packet carrying a batch, MUST be the same size as that of a forward packet carrying data.

Anything else that needs a size (the number of SURBs in a batch, a later reliability layer's segment size) MUST take it from the same source.

#### Scenario: Replies do not stand out by size
- **WHEN** a reply packet and a forward packet are built at the same MTU
- **THEN** their sphinx payloads are the same size

#### Scenario: A batch does not stand out by size
- **WHEN** a packet carrying a batch and a packet carrying data are built at the same MTU
- **THEN** their sphinx payloads are the same size

#### Scenario: A message chunks alike whatever its destination
- **WHEN** the same data is sent once to a recipient and once to a sender tag
- **THEN** both are split into the same number of chunks of the same size

### Requirement: NYM-REQ-00632 — The wire layout of the frame, the status, the batch and the messages is fixed

All integers SHALL be big-endian, except the frame's kind, which is little-endian, as in every LP frame header.

| Item | Layout | Size |
|---|---|---|
| Payload frame | `kind` u16, little-endian (7 data, 8 reply data, 9 batch), 14 attribute bytes, then the content | 16 bytes before the content |
| Data | attributes: unused; content: what the reliability stage handed on, a chunk of a message | 16 bytes and the chunk |
| Reply data | attributes: the status in the first 8 bytes; content: as for data | 16 bytes and the chunk |
| Batch | attributes: `epoch_id` u32, `key_rotation_id` u32, `batch_number` u32 in the first 12 bytes; content: a 16-byte sender tag, then SURBs to the end | 32 bytes and 368 per SURB |
| Status | `available` u16, `wanted` u16, `batch_number` u32 | 8 bytes |
| SURB in a batch | sphinx header, payload key seed (16 bytes), first hop's node id u32 | 368 bytes at five hops |
| Message | one byte naming the type, then: plain data; or a 16-byte sender tag and data | 1 or 17 bytes before the content |

Attribute bytes a kind does not use MUST be written as zero. A batch has no count field: its SURBs are what follows the sender tag in its frame's content, and a batch whose remaining bytes are not a whole number of SURBs MUST be refused. A payload too short for a frame header, or a batch too short for its sender tag, MUST be refused. A message whose type byte names neither type, or that is too short for its type, MUST be refused.

#### Scenario: A status is eight bytes
- **WHEN** Bob writes a status reporting `available` 10, `wanted` 96 and batch number 7
- **THEN** it is 8 bytes, and Alice reads back the same three values

#### Scenario: A batch's fields are in the attributes
- **WHEN** Alice sends a batch built in epoch 9 under key rotation 4 with batch number 7
- **THEN** Bob reads those three values from the attributes of its frame

#### Scenario: A batch's SURBs run to the end of its content
- **WHEN** the content of a batch's frame is a 16-byte sender tag followed by 2208 bytes
- **THEN** Bob decodes 6 SURBs

#### Scenario: A ragged batch is refused
- **WHEN** the bytes after a batch's sender tag are not a multiple of the SURB size
- **THEN** the batch is refused and nothing is filed

#### Scenario: A truncated message is refused
- **WHEN** a message of Alice's data is shorter than its type byte and sender tag
- **THEN** it is dropped

### Requirement: NYM-REQ-00633 — A SURB is usable in its epoch and for one overlap after it

A SURB belongs to the epoch its batch names. After an epoch change, SURBs of the old epoch SHALL stay usable for an overlap: one hard-coded value of about 10 minutes that Alice and Bob both use and that MUST NOT be configurable, since the two have to agree on it.

"Epoch end" is, for each side, the moment it first sees the newer epoch: Alice when her own topology shows it, Bob when a batch from that Alice names it or when his own topology shows it, whichever comes first. Alice's expiry of recovery material is specified in `lp-reply-surb-supply` and Bob's rules for his piles in `lp-reply-surb-store`; both are measured from that side's epoch end: Alice keeps her material for the overlap and one minute more, for replies still in transit, and Bob keeps an old pile for at most the overlap, giving it up sooner by those rules. An epoch a side skipped entirely, having seen no topology for more than an epoch, gets no overlap: its SURBs and recovery material go at once.

SURBs are not built ahead of an epoch change.

#### Scenario: Old-epoch SURBs still work just after an epoch change
- **WHEN** Bob replies with a SURB of the previous epoch one minute after Alice's topology moved to the new one
- **THEN** Alice still holds its recovery material and reads the reply

#### Scenario: Bob learns of the new epoch from Alice's batch
- **WHEN** a batch naming a newer epoch reaches Bob before his own topology shows that epoch
- **THEN** that arrival is epoch end for that tag at Bob

### Requirement: NYM-REQ-00634 — Replies are not acknowledged or retransmitted

A reply sent with a SURB SHALL be sent once. The SURB layer MUST NOT acknowledge replies or retransmit them, matching forward traffic on LP. A SURB yields at most one packet, so anything re-sent later by a reliability layer spends a new SURB.

#### Scenario: A lost reply is not re-sent
- **WHEN** a reply packet is lost on its way to Alice
- **THEN** nothing in the SURB layer sends it again

