## ADDED Requirements

### Requirement: A reply SURB on LP is a single-seed SURB that ends at its creator

Two roles are used in this spec and in `lp-reply-surb-supply` and `lp-reply-surb-store`. Alice is the anonymous client that builds reply SURBs and reads the replies. Bob holds her SURBs and spends one per reply packet; he is a service provider or another LP client, and he MUST be assumed capable of malice.

Alice SHALL build every reply SURB as a single-seed SURB of sphinx version 260, over a route of three mixes, the egress gateway she is reached through, and herself as the final hop. Each SURB MUST carry a non-zero identifier drawn at random for that SURB, and Alice MUST keep the recovery material the construction returns (the identifier and one payload key seed per hop). The recovery material MUST NOT leave her client.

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

### Requirement: A SURB is handed over as its header, one seed and the first hop's node id

What Alice sends for each SURB SHALL be exactly the sphinx header, the single payload key seed and the node id of the route's first hop: 368 bytes for a five-hop route. The sphinx first-hop address MUST NOT be sent, because an LP entry gateway forwards by node id. There is no separate reply encryption key and no digest prefix on a reply: the seed protects the payload and the header's identifier tells Alice which SURB was used.

Both sides SHALL store seeds and derive payload keys only when a SURB is used.

Bob SHALL build a reply as a sphinx packet made of the stored header and a payload encapsulated with the stored seed, and SHALL name the stored node id as the hop his gateway forwards it to.

#### Scenario: What Bob receives for a SURB
- **WHEN** Bob decodes a SURB from a batch
- **THEN** he holds a sphinx header, one payload key seed and a node id, and nothing else

#### Scenario: A reply is forwarded by node id
- **WHEN** Bob sends a reply with a SURB
- **THEN** the frame carrying it names the SURB's stored node id as the next hop

### Requirement: SURBs travel in batches that fill one sphinx packet and name their epoch

SURBs SHALL be sent in batches. A batch carries the epoch id and the key rotation id of the topology snapshot its SURBs were built from, a batch number, and the SURBs. Alice MUST build all SURBs of a batch from one topology snapshot, so that a batch never mixes epochs. Batch numbers MUST increase with every batch she issues in a conversation.

By default a batch SHALL hold as many SURBs as fit one sphinx packet, a number derived from the chunk size of a message to a recipient and not written as a constant: 6 at the standard MTU. Larger amounts MUST be sent as several batches. The size MAY be overridden only through the client's debug config, since a non-default size is visible to Bob.

A batch SHALL travel as a message of its own and MUST NOT be attached to a data message. Bob MUST accept a batch that arrives as a multi-packet message.

One batch per packet is the default because LP does not retransmit: a batch spread over several packets is lost whole when any one of them is.

#### Scenario: A default batch fits one packet
- **WHEN** Alice builds a batch of the default size
- **THEN** the message carrying it is a single fragment, and a batch with one more SURB would be two

#### Scenario: A batch names one epoch
- **WHEN** Alice's topology moves to a new epoch while she is issuing
- **THEN** every batch carries the epoch id and key rotation id of the snapshot all of its SURBs were built from

#### Scenario: Batch numbers increase
- **WHEN** Alice issues three batches in a conversation
- **THEN** each carries a higher batch number than the one before

#### Scenario: A batch over several packets is accepted
- **WHEN** a batch larger than one packet arrives at Bob as a multi-packet message
- **THEN** it is reassembled and its SURBs are filed like any other batch's

### Requirement: LP has its own message types, and a reply is plain data

On the LP path a message SHALL be one of three types: plain data; Alice's data, carrying her sender tag; or a batch, carrying her sender tag so that Bob can file it. The types MUST encode themselves, with no version byte and no flag bits. A message is padded to whole fragments and unpadded as plain bytes. The classic message formats (`NymMessage`, `RepliableMessageContent`, `ReplyMessageContent`) MUST NOT change.

A reply that Bob sends with a SURB SHALL be plain data. It carries no sender tag, because Alice finds the conversation from the SURB's identifier, and his status is not part of the message.

A received message that is none of the three types MUST be dropped.

#### Scenario: Alice's data carries her tag
- **WHEN** Alice sends data in a conversation
- **THEN** the message Bob decodes carries her sender tag for that conversation and the data

#### Scenario: A batch carries her tag
- **WHEN** Alice sends a batch
- **THEN** the message Bob decodes carries her sender tag for that conversation and the batch, and no data

#### Scenario: A reply is plain data
- **WHEN** Bob replies to a sender tag
- **THEN** the message Alice reassembles is plain data

#### Scenario: An unknown message is dropped
- **WHEN** a reassembled message is none of the three types
- **THEN** it is dropped and nothing is delivered

### Requirement: Applications use LP's own calls, and the classic-shaped calls stay mapped onto them

A client is either classic or LP for its lifetime. On LP an application SHALL be able to send plain data to a recipient, send data in the conversation with a recipient while asking for an opener larger than the default, send data to a sender tag, and close the conversation with a recipient. What it receives SHALL be data together with who it is from: a sender tag for data from an Alice, the recipient who replied for a reply, and nothing for plain data.

The SDK SHALL offer these as methods and types of their own on its client, which fail on a classic client. Its classic-shaped calls MUST keep working on an LP client: a regular message is plain data; an anonymous message is data in the conversation with its recipient, whose `reply_surbs` is the opener request (when the message opens the conversation the opener is the larger of the default and `reply_surbs`, rounded up to whole batches; on later messages it is ignored); a reply message is data to a sender tag; a premade packet is refused. A message received through the classic-shaped calls carries the sender tag for data from an Alice and no sender for a reply or plain data.

Which recipient replied is reported only through LP's own received type, because the classic received type has a sender tag and nothing else and goes away with the classic path.

#### Scenario: Bob's application learns the sender tag
- **WHEN** Alice sends data in a conversation
- **THEN** Bob's application receives the data together with her sender tag

#### Scenario: Alice's application learns who replied
- **WHEN** Bob replies and Alice's application reads the message through LP's own call
- **THEN** it receives the data together with the recipient of that conversation

#### Scenario: A reply read through the classic-shaped calls has no sender
- **WHEN** Alice's application reads that reply through the SDK's classic-shaped calls
- **THEN** it receives the data with no sender tag

#### Scenario: A small reply_surbs opens with the default opener
- **WHEN** an anonymous message with `reply_surbs` 10 opens a conversation on LP
- **THEN** the opener is 3 batches

#### Scenario: A large reply_surbs asks for a larger opener
- **WHEN** an anonymous message with `reply_surbs` 60 opens a conversation on LP
- **THEN** the opener is 10 batches

#### Scenario: reply_surbs is ignored once the conversation is open
- **WHEN** a later anonymous message to the same recipient carries `reply_surbs` 60
- **THEN** no opener is sent with it

#### Scenario: An LP call on a classic client fails
- **WHEN** an application calls one of LP's own methods on a classic client
- **THEN** the call fails and nothing is sent

### Requirement: Every reply packet carries Bob's status, written when its SURB is taken

Every reply packet SHALL carry Bob's status in front of its fragment: how many SURBs he holds for the tag once this one is taken, how many more he wants, and the highest batch number he has received in the conversation. The status MUST be written at the moment the SURB for that packet is taken, and MUST NOT be fixed when the message is built or chunked. It is not part of the reply message. Bob sends no status without data.

Alice SHALL read the status as soon as she has recovered a reply's plaintext, before reassembly, so that a reply whose message never completes still delivers its status.

A status fixed before the packet waits for a SURB would be as old as the wait: Alice would count the SURBs Bob spent meanwhile as still travelling to him, and a download with packets queued at Bob would lose its supply.

#### Scenario: A packet that waited carries current numbers
- **WHEN** a reply packet waits for a SURB while two batches arrive and are spent on packets ahead of it, and is then sent
- **THEN** its status reports the highest batch number Bob has received at that moment and what he holds then

#### Scenario: Every packet of a multi-packet reply carries a status
- **WHEN** Bob sends a reply of three fragments
- **THEN** each of the three packets carries its own status

#### Scenario: A status is read from an incomplete message
- **WHEN** one of a reply's three packets is lost
- **THEN** Alice has read and applied the status of each of the two that arrived

### Requirement: A reply packet is the size of a forward packet, and both chunk sizes come from one source

The chunk size of a message SHALL be the frame budget less the routing security overhead for that message's destination. The overhead for a message to a sender tag includes the status, so such a message is chunked into fragments smaller by the size of the status than those of a message to a recipient: 2407 bytes for a recipient and 2399 for a sender tag at the standard MTU. The sphinx payload of a reply packet MUST be the same size as that of a forward packet.

A message is wholly to a recipient or wholly to a sender tag, and one pipeline type MUST chunk either at the size of its destination. A batch is a message to a recipient. Anything else that needs a chunk size (a later reliability layer's segment size) MUST take it from the same source for the kind of message it sends.

#### Scenario: Replies do not stand out by size
- **WHEN** a reply packet and a forward packet are built at the same MTU
- **THEN** their sphinx payloads are the same size

#### Scenario: A message is chunked at the size of its destination
- **WHEN** the same data is sent once to a recipient and once to a sender tag
- **THEN** the fragments to the sender tag are smaller by the size of the status

### Requirement: The wire layout of the status, the batch and the messages is fixed

All integers SHALL be big-endian.

| Item | Layout | Size |
|---|---|---|
| Status | `available` u16, `wanted` u16, `batch_number` u32 | 8 bytes |
| SURB in a batch | sphinx header, payload key seed (16 bytes), first hop's node id u32 | 368 bytes at five hops |
| Batch | `epoch_id` u32, `key_rotation_id` u32, `batch_number` u32, then SURBs to the end of the message | 12 bytes and 368 per SURB |
| Message | one byte naming the type, then: plain data; or a 16-byte sender tag and data; or a 16-byte sender tag and a batch | 1, 17 or 29 bytes before the content |

A batch has no count field: it is the whole of its message, so its SURBs are what follows the header, and a batch whose remaining bytes are not a whole number of SURBs MUST be refused. A message whose type byte names none of the three types, or that is too short for its type, MUST be refused.

#### Scenario: A status is eight bytes
- **WHEN** Bob writes a status reporting `available` 10, `wanted` 96 and batch number 7
- **THEN** it is 8 bytes, and Alice reads back the same three values

#### Scenario: A batch's SURBs run to the end of the message
- **WHEN** a batch message carries a 12-byte header followed by 2208 bytes
- **THEN** Bob decodes 6 SURBs

#### Scenario: A ragged batch is refused
- **WHEN** the bytes after a batch's header are not a multiple of the SURB size
- **THEN** the batch is refused and nothing is filed

#### Scenario: A truncated message is refused
- **WHEN** a message of Alice's data is shorter than its type byte and sender tag
- **THEN** it is dropped

### Requirement: A SURB is usable in its epoch and for one overlap after it

A SURB belongs to the epoch its batch names. After an epoch change, SURBs of the old epoch SHALL stay usable for an overlap: one hard-coded value of about 10 minutes that Alice and Bob both use and that MUST NOT be configurable, since the two have to agree on it.

"Epoch end" is, for each side, the moment it first sees the newer epoch: Alice when her own topology shows it, Bob when a batch from that Alice names it or when his own topology shows it, whichever comes first. Alice's expiry of recovery material is specified in `lp-reply-surb-supply` and Bob's rules for his piles in `lp-reply-surb-store`; both are measured from that side's epoch end with the same overlap.

SURBs are not built ahead of an epoch change.

#### Scenario: Old-epoch SURBs still work just after an epoch change
- **WHEN** Bob replies with a SURB of the previous epoch one minute after Alice's topology moved to the new one
- **THEN** Alice still holds its recovery material and reads the reply

#### Scenario: Bob learns of the new epoch from Alice's batch
- **WHEN** a batch naming a newer epoch reaches Bob before his own topology shows that epoch
- **THEN** that arrival is epoch end for that tag at Bob

### Requirement: Replies are not acknowledged or retransmitted

A reply sent with a SURB SHALL be sent once. The SURB layer MUST NOT acknowledge replies or retransmit them, matching forward traffic on LP. A SURB yields at most one packet, so anything re-sent later by a reliability layer spends a new SURB.

#### Scenario: A lost reply is not re-sent
- **WHEN** a reply packet is lost on its way to Alice
- **THEN** nothing in the SURB layer sends it again
