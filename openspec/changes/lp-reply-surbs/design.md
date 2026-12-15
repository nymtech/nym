## Context

Two roles are used throughout. Alice is the anonymous client: she builds SURBs, hands them to Bob, keeps the recovery material and is the only one who can read a reply. Bob holds her SURBs and spends one per reply packet. A service provider (IP packet router, network requester) is Bob for every client, and an LP client is Bob whenever it replies to another client. Bob may be malicious and the design assumes it.

What shapes the design:

- On the LP data path the client is the last sphinx hop. A route is three mixes, the egress gateway and the recipient, which is the five hops sphinx allows. The entry gateway forwards without processing and is told the next hop by node id (`ForwardSphinxFrameAttributes`), never by the address a sphinx SURB stores.
- LP neither acknowledges nor retransmits, and has no cover traffic. A message arrives only if every one of its packets does, and LP refuses to send one over 64 KB.
- sphinx-packet 0.8 has single-seed SURBs (version 260). The user of the SURB gets only the last hop's payload key seed and adds one layer; every hop removes one; the creator keeps a `SurbReplyRecovery` (the identifier and one seed per hop) and is the only one who can undo the layers. The identifier must be non-zero and reaches the final hop in the clear, so it is what the recovery material is found by. Forward packets on LP carry the all-zero identifier.
- Classic reply SURBs do not fit. They are version 259 (every hop's seed goes to Bob), carry a separate reply key and a 32-byte digest prefix because the gateway is the last hop there, are supplied on request (one SURB can draw 500 from Alice, with no count of what Bob holds), guess a SURB's validity from when it was received, and repair loss by retransmission.
- An epoch is an hour. A client learns of a new epoch from its topology refresh, every 5 minutes. An embedded provider reads its topology through its node's nym-api cache and can be about 15 minutes behind. nym-node has no chain view of the epoch. Topology metadata carries the current epoch id and key rotation id together.
- Nodes today forward to any known node whatever its layer, so a SURB built in an old epoch still routes, for as long as nodes accept its key rotation (through the first epoch of the next rotation). A planned rule (forward only to the next layer) will end that at the epoch; it has to accept previous-epoch next hops for as long as Bob may still use an old pile, or the overlap goes with it.
- The LP pipelines: a message is chunked, then passes the reliability, obfuscation and routing security stages, then framing and transport. The routing security stage takes one chunk and returns one. The client's pipelines live as clones inside a worker pool, called once per job and never ticked; a provider's `SpOutbound` owns one pipeline and ticks it every millisecond. A chunk is 2407 bytes at the standard MTU. Inbound, one message reconstructor is shared by every worker and swept on every fragment.
- A mixnet test with one faulty node and two or three subpar ones dropped about 22% of packets for one epoch and none the next. That is an edge case rather than the expected loss on LP, but it sets the bar: at loss p in each direction Alice has to issue 1/(1-p)^2 SURBs for every reply she receives just to keep Bob level, 1.06 at 3% and 1.64 at 22%.

## Goals / Non-Goals

**Goals:**

- Let a provider or a client answer an LP client that has not revealed its address, with replies only that client can read.
- Honest users come first. A conversation must keep going through failures, slower if need be but never stopped. A malicious Bob is bounded or caught only where that is possible without breaking this.
- Alice owns the supply: what Bob holds is decided by her count and her limits, not by what he asks for.
- Replies look like forward packets on the wire.
- Bob's side is one implementation, used by the client's LP pipeline and by a provider's.
- The classic mixnet path and its message formats stay as they are.

**Non-Goals:**

- Reliability for replies. The reliability stage stays a no-op until KCP is wired into LP, and classic's retransmission half is not ported.
- Catching a Bob who under-reports what he holds. A check exists on paper (a status promises a number, and more replies than that from the same batches after the maximum transit prove a lie) but it fires only when he spends his hoard and its false alarms would cut off honest Bobs.
- Hiding the timing or volume of replies. Alice's upstream is an echo of Bob's replies until cover traffic exists.
- Saving anything: Bob's held SURBs and all of Alice's state live in memory only. Keeping a provider's SURBs across a restart is an explicit follow-up.
- SURBs built ahead of an epoch change. The next epoch's layers are not announced ahead of time.
- Tuning nym-kcp for LP.

## Decisions

### 1. Single-seed SURBs over a five-hop route, handed over as 368 bytes

Alice builds each SURB with `SURB::new_recoverable` over three mixes, the egress gateway and herself (her egress gateway alone in front of her when her client has mix hops disabled, as for her forward packets), with a random non-zero identifier. Bob receives the sphinx header (348 bytes), the one payload key seed (16) and the first hop's node id (4). The 32-byte sphinx first-hop address is dropped, because nothing on LP reads it. Both sides store seeds, not derived payload keys: holding either gives the same power, a seed is 16 bytes against 192, and the key is derived once either way. A reply is protected by the seed alone: the header identifier tells Alice which SURB was used, so there is no reply key and no digest prefix.

Bob builds a reply as `SphinxPacket { header, payload }` with `Payload::encapsulate_message`, both public in sphinx-packet 0.8, and frames it with the stored node id as the next hop. Alice needs the header and seed out of the `SURB` she built, whose fields are private and have no accessor. A patch release of sphinx-packet adds `SURB::into_parts`, which returns the header, the first hop's address and the seeds; Alice drops the address and refuses a SURB that does not hold exactly one seed. Cutting that release is the first group of tasks. Nothing before the SURB-building group needs sphinx, so the release does not hold up the start, but it is work in another repository with its own review and publish, so it is started first and the SURB builder is written against it. Slicing the documented layout of `SURB::to_bytes` (`HEADER || FIRST_HOP_ADDRESS || SEEDS`) would work without a release and was the earlier plan; it is not taken, because it is code written only to be replaced.

### 2. A batch fills one packet and names its epoch, its key rotation and its number

SURBs travel as `SurbBatch { epoch_id, key_rotation_id, batch_number, surbs }`, 6 SURBs at the standard MTU, the count derived from what her outbound pipeline's chunking stage says one chunk holds of a message (Decision 13). Alice builds a batch from one topology snapshot, so a batch never mixes epochs, and both ids are read from that snapshot. Larger amounts go as several batches.

One batch per packet, because LP does not retransmit: a batch spread over several packets is lost whole when one is, and each single-packet batch is usable when it arrives. The key rotation id travels with the batch because Bob has to frame a reply with the rotation the SURB was built under, and deriving it from the epoch id needs the rotation schedule, which no LP pipeline holds. The batch number counts up per conversation and is what lets Alice tell a batch still travelling from one that was lost (Decision 5).

The batch size is not a setting in this change (Decision 21). Bob accepts a batch that arrives as a multi-packet message, through ordinary reassembly.

### 3. LP has its own message types, and a reply is plain data

On the LP path three message types replace `NymMessage`: plain data; Alice's data, carrying her sender tag; and a batch, carrying her sender tag so that Bob knows which tag to file it under. The types encode themselves, with no version byte and no flags.

A batch always travels alone. Letting one ride on a data message was in the first design and is dropped: every supply rule produces batches from the tick, not from the application's messages, so nothing ever put one there, and the one clear saving (3 packets instead of 4 when a conversation opens with a small message) does not pay for a fourth layout, a rule for sizing a batch around data, and a request that takes its first SURBs with it when it is lost. The classic formats are left alone.

An LP message travels as its own bytes: it is encoded before the chunking stage and decoded after reassembly, and no classic message type is left on the LP path. nym-sphinx hangs its padding on `NymMessage` and `PaddedMessage`, while its fragment code works on bytes, so the LP chunking stage pads and unpads the bytes itself (the marker byte, then zeros to whole fragments, and the cut at the last marker on the way back), written once in client-core's LP module for the client's and the provider's pipelines and for the inbound they share.

How the stage splits, frames and pads is still its own business. Today's fragmentation and reassembly are a temporary step that is due to be replaced, so this change adds nothing to nym-sphinx's chunking for them and names their header and padding nowhere outside the stage. A plain-bytes chunking API in nym-sphinx was the earlier plan and is dropped as new code for a mechanism on its way out. Leaving the classic wrapper in place was considered too, as the smallest change, and not taken: LP would keep importing the classic message type in both pipelines and in the shared inbound, which is what would hold up removing it with the classic path.

Bob's reply is plain data. It needs no sender tag, since Alice finds the conversation from the identifier, and his status is not part of the message (Decision 6).

### 4. A conversation is a recipient

Alice keeps exactly one sender tag per recipient for the life of the client process, as classic does. A restart starts fresh tags. Her count and her limits are per conversation and never shared across recipients: a shared count would let two recipients working together link her tags, by holding back SURBs on one and watching top-ups on the other.

The cost is that a Bob can always tell that two sessions from one running client are the same client. Several conversations with one recipient were rejected: nothing in the first-party clients needs them.

### 5. Bob's status is trusted, and Alice sets her count from every one

Bob's status is `ReplySurbStatus { available, wanted, batch_number }`: everything he holds for the tag across piles, how many more he wants, and the highest batch number he has received. On each status Alice sets her count to `available` plus the SURBs in batches numbered above `batch_number`, up or down. Batches are numbered consecutively and each holds the batch size, so that is the count of batches between `batch_number` and her next number times the batch size, and she keeps no record of the batches themselves. Between statuses the count moves with what she issues and redeems. Loss in either direction, an eviction or a restart at Bob is repaired by the next status.

A fixed allowance for write-offs was the first design and starves an honest conversation: at 22% loss it is used up within a couple of megabytes. An allowance or ratio loose enough for that loss no longer bounds a liar. Waiting out the maximum transit before writing a gap off was rejected because at that loss about 55 SURBs die per second against a ceiling of 264.

She applies every status as it arrives, with no test for which is newer. Nothing in a status orders two of them reliably (a batch that was overtaken raises `available` without raising `batch_number`), and her inbound workers finish in any order. A status applied after a newer one reads too high by what Bob spent in between, or too low by an overtaken batch that landed in between; the next status corrects either, and the issue-rate cap (Decision 8) keeps a miscount during a burst from re-issuing more than one ceiling in a second. A counter in the status would order them exactly, at 2 more bytes per reply packet and a counter per tag at Bob, and was not taken.

Reordering makes the count read low for longer than one status. A batch overtaken by a later-numbered one counts as lost while it is still on its way; once it lands, `available` rises and the next status corrects the count, but while Bob has a backlog he spends each SURB as it lands, `available` stays near zero, and nothing corrects it. So during a backlog Alice keeps more than a ceiling in flight, bounded only by the issue-rate cap: in the simulated link of Decision 22, at 0.5 to 1.5 s each way, a backlog download carries about 1.6 times what an exact timeline does (211 replies a second against 132). The excess is spent, not wasted, and Bob still holds at most his per-tag cap; without a backlog it piles up at Bob and his cap trims it. Writing a batch off only once it is some batches or some time behind the highest was considered and not taken: the first slows the repair of real loss this decision rests on, the second needs the record of batches it dropped.

Re-basing changes the count only. `available` is a number, so Alice cannot tell which SURBs it covers, and their recovery entries stay until they expire.

### 6. The status is written when the SURB is taken, in front of every reply fragment

The routing security stage writes the status (8 bytes, Decision 25) in front of the fragment at the moment it takes the SURB. Alice reads it as soon as she has recovered the plaintext, before reassembly.

A status inside the reply message would be fixed before chunking, while a packet can then wait for a SURB after chunking. With Q packets waiting for a tag, a released packet's status is older than the Q SURBs Bob has spent since; Alice counts those as in flight, and the reply rate becomes (264 - Q) / round trip, which is zero when the queue is full. Any download faster than the SURB loop fills the queue. Written at the take, the status is current however long the packet waited, and a reply whose message never completes still delivers it. Whatever later delays or paces replies has to hold them before the take, in the holding queue, so that the status stays current.

Bob sends no status without data. A change while he has nothing to send (a dropped pile, a short new pile after a lossy top-up) reaches Alice with his next reply.

Rejected: a separate status packet, as classic's SURB request is (every one costs a SURB, 8% of a download at one per 12, and needs a sending rule); the LP frame attributes (they are per link, rewritten and readable at every hop, so a value copied through would tag the reply across the whole route); reserving the bytes in forward packets too.

### 7. Supply follows a level, up to a ceiling of 264

Alice keeps a level per conversation, the stock she aims to keep at Bob. It starts at the opener, restarts at the top-up size each epoch, is raised to `available + wanted` whenever a status asks for more, up to the ceiling, and does not go down within an epoch. She issues whole batches whenever her count is at least a batch below the level, so a replacement batch for every six replies and the repair after a loss are one rule.

`wanted` is Bob's shortfall: the packets waiting for the tag plus what brings his stock back to his low threshold. A packet that takes a SURB at once has nothing waiting behind it, so a backlog shows in a status only once packets wait, and the first large reply of an epoch reaches the ceiling a round trip after its first statuses. Counting the chunks of a message still to come was tried and taken out: it sees one message, and no LP sender hands over one large enough for it to matter (a client's limit is 28 chunks). He never reports `available + wanted` above his own per-tag cap, so her level cannot exceed what he will keep whatever either side has configured.

The default ceiling is 264 SURBs, about 256 reply packets a round trip plus one batch in transit, rounded up to whole batches of the batch size: 44 batches of 6. Nothing on LP has a window before KCP; once KCP is wired in, both of its windows are sized to match the ceiling. The ceiling gates replacements and `wanted`; the epoch top-up and the silence pushes are outside it. It bounds what a Bob who reports truthfully holds.

The restart each epoch is how the level comes back down for a conversation that once ramped. Its cost is in Risks.

### 8. At most one ceiling's worth is issued to a conversation per second

What the level rule issues, the opener included, is capped at one ceiling's worth (264 SURBs) per conversation in each one-second window, a new window starting at the first tick a second or more after the previous one started. Anything over waits for a later tick: delayed, never dropped. A fixed window lets up to two ceilings' worth out within one second across a boundary; the long-run rate is the same, and an exact sliding window would need a queue of order times per conversation.

Without it a Bob who lies in his status controls `batch_number` as well, makes her count zero every time, and gets a full ceiling for every reply packet he sends, each of which costs him one SURB: geometric growth until her CPU or uplink is the limit, with batch building ahead of her own data (Decision 15). Honest flows fit under the cap at the design's numbers: the ramp from the opener is 246 SURBs at once, and a full-speed download issues 132 a second at a 2 s round trip on an exact timeline. With the reordering of a real route its count reads low (Decision 5) and it issues more, up to the cap: about 200 a second at 22% loss in the simulated link. The cap becomes a throughput ceiling of 264 packets a second (about 5 Mbit/s) when the round trip is under a second, and a download over a reordering route comes close to it sooner.

### 9. An opener of three batches, and a top-up once per epoch

A conversation starts with 3 batches (18 SURBs). The opener is a starting level: when a conversation becomes active its level is raised to at least the opener and the level rule issues what her count lacks, so a reopened conversation whose count still covers its level is sent nothing more, and one coming back after an epoch change, which restarted its level at the top-up size, is sent up to that. The opener covers only the first round trip: Bob's first status asks for his low threshold (Decision 7), so from then on every conversation keeps at least the threshold, 66 SURBs, whatever its traffic, which costs 48 SURBs more than the opener once, in a conversation's first epoch. The opener is one of her supply values (Decision 21), not set by the code that opens the conversation: a larger opener on request would save one round trip on a first reply larger than the opener, at the price of a parameter through client-core and the SDK and a value every recipient sees, and is left to a follow-up if an application needs it. Once per epoch Alice sends a top-up of at least Bob's low threshold (66 SURBs), spread over a uniform delay of 0 to 5 minutes, whatever her count says. It has to be outside the ceiling: a stock that ramped to the ceiling in the old epoch is still counted through the overlap, and without the top-up Bob's new pile would never reach his threshold. The delay keeps idle conversations from all moving at her one topology refresh.

### 10. Silence pushes, because a Bob with no SURBs cannot say so

Two things arm a push. While Alice has sent data that no reply has followed, she waits 10 s from the first such data (later data does not restart the wait, or an Alice who keeps sending would never push) and pushes one batch, then one more at doubling waits up to 60 s until a reply arrives. And when replies were arriving and then stop, she sends 5 single-batch pushes (after 10, 20, 40, 60 and 60 s) and gives up. Any reply resets both. Silence pushes are outside the ceiling and the issue-rate cap, because they have to go out when her count says Bob is full, which is what it says after he restarts.

Every push is a single batch: a push only has to let him speak, and one batch is enough for him to reply with a current status, which she refills from. Making the first push of the first arm an opener was considered, so that the attempt survives loss (all three packets are lost about 1% of the time at 22%, one batch 22% of the time) and Bob can answer with 18 packets at once. It was not taken, as not worth a second kind of push: it matters only once Bob has lost his stock, and there it costs about 4 s on average at 22% loss and well under a second at 3%, with a backlog draining one round trip later. The second arm exists for a stream where only Bob sends, hit by an outage in which he spent his whole stock unheard; it helps only when the outage is shorter than the run.

### 11. Supply only while a conversation is active

A conversation is active while application data was sent to the recipient, or a reply packet from it was recovered, within the idle timeout (one epoch by default). A packet counts whether or not its message completes: it is recorded with the status it carries, under the same lock, and a Bob who wanted to keep a conversation active could send one-fragment messages anyway. After the timeout Alice issues nothing to it. Outstanding SURBs expire on their own, the tag is kept, and the conversation is active again with her next message, which is supplied up to her level again (at least the opener, Decision 9), or with a reply from Bob while he still holds a live SURB.

Bob's replies count as activity so that a stream where only Bob sends is not cut by the timeout. The price is that the timeout bounds only a Bob who goes quiet (see Risks). An explicit close, which would end the supply of a Bob who keeps replying, is a follow-up: the supply state already has it (a closed conversation is issued nothing and reopens with her next message), but no call of the client reaches it in this change, and the inbound side does not drop a closed conversation's replies.

### 12. A SURB belongs to its epoch, with one overlap both sides share

After an epoch change, old-epoch SURBs stay usable for an overlap: one hard-coded network-wide constant of about 10 minutes (the 5-minute client topology refresh plus nym-api's lag). It is a constant because Alice and Bob must agree on it.

"Epoch end" is, for each side, the moment it first sees the newer epoch: Alice in her topology, Bob in a batch from that Alice or in his own topology, whichever comes first. Alice drops a SURB's recovery entry, and stops counting it, at the end of its epoch plus the overlap plus one minute for replies in transit. When an overlap ends she caps her count at the unredeemed SURBs of the epochs still alive. The cap falls when only the newest epoch is alive, so one counter per conversation holds what it needs: the SURBs ordered in the epoch the tick knows and not yet redeemed, counted by the epoch the tick ordered the batch in, raised when a batch is ordered, lowered when a reply on one of them is recovered, and started again at zero when the epoch changes. A batch built from a topology that moved in the moment after the tick ordered it is counted under the older epoch; the cap is then one batch low, once an epoch, and the next status corrects the count.

Bob files SURBs per tag in one pile per epoch, and:

1. uses the newest epoch's pile first;
2. keeps no older pile while the newest holds his low threshold or more; below it, older piles are kept as a fallback, and that includes old-epoch SURBs that arrive late;
3. stops using a tag's older piles 5 minutes after the first newer-epoch batch arrives on that tag, and in any case one overlap after his own topology first shows the newer epoch. After that cutoff an older-epoch batch is dropped on arrival, and `available` never counts a pile he will not use;
4. accepts epoch ids only up to his known epoch + 1.

So a tag holds piles for at most two epochs, the newest and the one before it; a batch older than both is dropped on arrival, which only a misbehaving sender produces.

The cutoff in rule 3 follows Alice's batches because her clock decides when the recovery material goes: a newer-epoch batch can only have been built after she switched, and her top-up lands within 5 minutes of that, so his cutoff falls at most about a transit after her switch plus 10 minutes. On his own topology clock a provider could keep using old SURBs for about 15 minutes after she had forgotten them. The fallback in rule 2 matters more than it looks: the top-up is exactly the threshold, so at 22% loss it arrives whole only 6% of the time.

### 13. Every size comes from the frame budget, and a reply chunk is 8 bytes smaller

The chunk size is the frame budget less the routing security overhead, and from it come the per-batch SURB maximum and, once KCP is wired in, its segment size. A message to a recipient chunks at 2407 bytes and one to a sender tag at 2399, because the status takes 8 bytes of every reply payload. The sphinx payload is the same size either way.

How much of a chunk is left for the message is the chunking stage's to say, since its own framing takes part of it: the stage reports, for a chunk size, the largest message that travels as one chunk, and the per-batch maximum is computed from that answer when the client starts. Nothing is derived as a constant from one chunker's header and padding, and nothing re-derives the pipeline's chunk size beside it, so a replaced chunker or a reliability overhead carries through by itself. Rejected: a constant chunk size with the fragment header and padding marker subtracted in the batch code, which would have gone stale silently on either change.

One pipeline type carries both: `RoutingSecurity::OVERHEAD_SIZE` becomes a method, `overhead_size`, and `chunk_size` is computed once `process` has the message. A message is wholly to a recipient or wholly to a sender tag, and that is known before chunking. Rejected: a second pipeline type for messages to a sender tag, and a special case in the chunker.

The two size methods are asked with what the overhead depends on and nothing more. The stage names that as a type of its own (`OverheadKind`) and reads it off a message's options, which is what `process` does for each message. On LP it is the sphinx packet a chunk becomes, forward or reply (`SphinxPacketKind`): a message to a recipient leaves as forward packets and one to a sender tag as reply packets. So the size of a chunk can be asked with no message and no address in hand, which is how a client and a provider compute their defaults when they start (Decision 21). Rejected: asking with a message's whole options, which made start-up build a recipient only to ask, on a provider one it has no use for.

### 14. Bob takes a SURB per emitted packet, and a packet without one waits

SURBs are taken one per emitted packet at the routing security stage, from the per-tag store, which stays correct once KCP adds retransmissions and acks. A packet with no SURB waits in a holding queue kept per tag by that stage (Decision 18), 264 packets by default. A full queue drops new packets for that tag and never pushes back on the input, which every tag shares: one conversation without SURBs must not stall every client of a provider. A held packet is also dropped once it has waited 60 s, so a vanished client's queue is gone within a minute and a returning one is never sent anything older.

To hold and release, the stage becomes `encrypt(Option<payload>, timestamp) -> Vec<payload>` and is called on every tick, as the reliability and obfuscation stages are. A held packet is absent from the result and released by a later call once a batch has landed, or dropped by one against the tick's time. The stage releases and drops once per tick, on the first call of a tick that reaches the sender-tag arm, which is a call with no input or with a chunk to a sender tag; a chunk to a recipient never touches the arm, so the client's pool, which sends only to recipients, never runs it. Once per tick because `process` calls the stage once per chunk, and going through every waiting tag per chunk would let a flood of held packets slow every reply. A new packet still queues behind those waiting for its tag, so a batch that lands in the middle of a tick releases them, in order, on the next. Before KCP a drop here is a loss like any other on LP. In client-core the sender-tag arm is `AnonymousReplyPreparer`, in the pipelines' shared `routing_security` module beside `overhead_size`, and only the pipeline the outbound tick runs holds one.

### 15. The client keeps one pipeline of its own for messages to a sender tag

The client's tick only moves queues, and its pipelines are clones inside worker threads that are never called without a job. A queue inside a clone would wait for that worker's next job and exist once per worker. So `ClientOutbound` keeps one pipeline of its own and, in its existing tick, runs messages addressed to a sender tag through it and calls it with no input otherwise; messages to a recipient stay in the pool. Building a reply from a SURB needs no key exchange, so the tick can afford it. A provider's `SpOutbound` already ticks one pipeline.

Alice's batches are not application input. Her supply logic produces them on the outbound tick from the per-conversation state. Building one is heavy (6 SURBs at five key exchanges each), so it runs in the pool, as a job of the same workers as her data. The worker writes nothing back into the conversation: its SURBs were counted when the tick ordered the batch. The issue-rate cap keeps one conversation to 44 batch jobs a second.

One job builds and sends a batch, and it skips nothing data goes through. The pipeline itself is the worker, and holds the recovery store and the client's own address for it: it builds the SURBs from one topology snapshot, so they all build or none does, enters their recovery material, and hands the batch to the same `process` data takes, as a message to the recipient through the client's main gateway. Its packets come back to the tick and leave through the same release as data, at no rate of their own. The entries go in before `process`, so a batch that comes to nothing leaves them until its epoch expires.

A batch is taken ahead of her data, whether the data was queued before it or after. The pool's queue is a channel with priorities, one bounded queue per priority, and a worker takes from the batch queue while it holds anything, so a batch waits only for the jobs the workers are already running. Each queue holds a fixed number of jobs per worker (64 for batches, 128 for data) and drops what arrives when it is full, so a client whose upload keeps the data queue full still queues the batches that keep its download supplied; only a burst beyond the batch queue is dropped. A further level of priority is one more queue in the same channel. Rejected: one queue with slots kept for batches and the tick putting batch jobs on it before the application's input, which puts a batch ahead of new data only and leaves it behind every job already queued; dispatching batches first with no slots kept for them, which under saturation drops a batch on every tick that frees no slot; keeping refused batches on the tick for its next turn, which never drops one but holds an unbounded list; ordering batches first at the release, which has nothing to order until a sending rate exists there.

A batch job that comes to nothing (no room in the batch queue; no topology or route; no gateway session) stays in her count. Bob is refilled once a later batch is acknowledged by a status, or by a silence push. Giving the SURBs back on failure was considered and not taken.

### 16. Batches and statuses never leave an inbound worker

The inbound pipeline holds shared handles to Bob's per-tag store and to Alice's per-conversation state, as it already does to the reassembler and the sessions. A worker files an arriving batch or re-bases a count itself, and the outbound side reads the same handles on its tick. Issuing on the tick and re-basing on a worker each run wholly under one lock per conversation, and a re-base computes the count from the conversation's next batch number, not from a count read earlier, so neither can undo the other.

Bob's store is shared as a whole behind one lock. Taking is already serial, since each side's outbound wraps every reply on one task, so only inbound filing runs in parallel, at about a sixth of the reply rate. The holding queues are not in the store, so they are not under this lock. The reply packet is built after the lock is released. The store's byte total is a counter; the least recently active tag holding SURBs is found by a walk over the tags, only when the store is over its cap, and one eviction frees a whole pile, so at most about one filing in 44 evicts once the store is full. The store also walks its tags once whenever the tick shows a newer epoch, dropping the piles the rules of Decision 12 no longer use and forgetting each tag left with none. A client that has gone is cleared this way within about an epoch of its last pile's cutoff, so the byte cap is not what collects it; a forgotten tag's highest batch number goes with it, as it does on an eviction. Locks per tag become worth their cost only if an outbound side ever wraps replies in parallel.

Only application data leaves a worker, together with the sender tag it carried, if any: Bob's application needs the tag to reply, and a reply or plain data has none, as on the classic path. The client's output changes from bare bytes to that, and `ClientUnwrappingPipeline`'s output becomes an associated type. Naming the recipient who replied, on Alice's side, is a follow-up; the conversation's handle already gives it without a lock. Rejected: a worker output enum routed by the handler, which would need a channel between a provider's two directions and delay a batch by a hop.

### 17. Receiving a reply

Alice processes a packet with her sphinx key as today. An all-zero identifier is a forward packet. A non-zero one is taken out of the recovery store, so that a SURB's reply is recovered at most once however many workers hold a copy: unknown means expired, duplicate or garbage and the packet is dropped; otherwise the plaintext is recovered outside the store's lock, the status read and applied, and the chunk handed to reassembly. A packet that fails recovery has spent its entry, which costs nothing, since Bob never sends a second reply on one SURB. Providers never build SURBs and drop non-zero identifiers.

Each entry names its conversation by Alice's sender tag, and the store keeps one handle per conversation, so an entry holds no handle of its own. Entries expire one epoch at a time, when the first epoch whose replies can still arrive moves, so the tick walks them once an epoch and otherwise finds nothing to do.

Reassembly is the one forward traffic already uses, untouched: a reply's chunk goes into the same shared reconstructor, and the message it completes is delivered with no sender. That message must be plain data: one that decodes as a conversation's data or as a batch is dropped, so that a Bob cannot pass his reply off as an anonymous sender's data, or file SURBs into her store, through the SURBs she gave him. With one reassembly for both paths only the chunk that completes a message is known to have come as a reply; a message whose chunks came both ways is something only a misbehaving peer produces. Rejected: accepting whatever decodes, which would let such a Bob pose as a sender with a tag of his choosing, plant SURBs under tags of his choosing up to her store's byte cap, and, if her application answered the fake sender, have her reply through SURBs he built, so that a first hop he runs sees her packets come from her gateway. Today's chunking and reassembly are a temporary step (Decision 3), so this change does not harden them. The earlier design did: a reconstructor per conversation, an incomplete set dropped after about 60 s by a sweep on the tick, and at most one ceiling's worth of incomplete sets per conversation. Those are now requirements on whatever replaces the reassembly (Follow-ups), and what their absence costs until then is under Risks.

### 18. Bob's memory: a cap per tag, and two byte caps

A per-tag cap (264 SURBs by default, excess dropped from the oldest pile first, and at least Alice's top-up size) and two byte caps: one over the store's piles, one over the holding queues of the routing security stage that owns them. Whoever builds each passes its cap in: 512 MiB per embedded provider and 64 MiB for a client, constants where each is built (Decision 21), the same values for both caps. Over the store's cap, the whole pile of the least recently active tag holding SURBs is evicted. Over the queues' cap, waiting packets are dropped from the tag holding the most. A queue flood therefore never costs an honest client its SURBs.

The holding queues live with the sender-tag arm of the routing security stage, not in the store, and are generic over that stage's packet, which reports its size in bytes. The store then holds SURBs only and does not depend on a pipeline's types, and the queues, which only the outbound side touches, stay out of the store's shared lock. The store learns how many packets wait for a tag when a SURB is taken, which is all `wanted` needs. Evicting a tag's pile leaves its waiting packets to their 60 s limit, or to a batch that lands first.

The cost of two caps at the same values is that a provider can hold about twice the old combined figure, 1 GiB at the defaults. A node running two providers can hold twice that again; a budget shared between providers was rejected. Rejected: one byte cap over piles and waiting packets together, which made the store hold the pipeline's packets.

An evicted client recovers through the silence push and Bob's next status.

### 19. Nothing is saved: both sides live in memory

Bob's piles are memory only, for a client and for a service provider alike. After a restart a provider holds no SURBs: a client's next request waits in the provider's holding queue, the client pushes a batch after 10 s, and the first reply's status brings a refill. That is about 10 s plus a round trip per client, once.

Saving a provider's piles on clean shutdown was in the earlier design, chosen when a restart meant up to an epoch of near-dead service per client because her count kept the old SURBs. With the status trusted and silence pushes that reason is gone, and saving is not a small addition: a new path in the provider's persisted config with its upgrade, a shutdown hook over a store several threads share, reloading with expiry, and payload key seeds at rest. It is left to an explicit follow-up, together with periodic saving. That follow-up has to save each tag's highest batch number with its piles, or a reloaded Bob reporting none would make Alice count every batch she ever issued as in flight.

Alice's side (recovery store, counts, levels, sender tags) is memory only. A restart starts fresh conversations with new tags, and old SURBs age out.

### 20. Service providers on LP answer only through SURBs

The explicit-address reply path goes away. A request arriving over LP reaches the provider with the sender tag it carried, and the provider replies to that tag. `LpOutboundOptions` names its destination as a recipient or a sender tag (`LpDestination`). A provider's outbound pipeline wraps only messages to a sender tag: what a provider hands over names the tag, and the route selection the explicit-address path used is gone from it.

### 21. Where the values live

None of Alice's or Bob's values is a setting in this change. Alice's (batch size, ceiling, issue-rate cap, opener, top-up size and delay, silence-push schedule, idle timeout) and Bob's (per-tag cap, low threshold, queue bound, the 60 s limit) take their defaults; his two byte caps are constants where a client and a provider build their store and holding queues; the overlap is a constant.

Settings for them are a follow-up, and where they would live is already settled: Alice's in their own section of the client's debug config, for experiments only, since a non-default value is visible to Bob and the same for every recipient; Bob's as hidden, env-overridable nym-node settings for an embedded provider and the debug config for a client.

The defaults that depend on the batch size are computed when a client or a provider starts, not written as constants, in one value holding all three of the state's configs. The default batch size is the per-batch maximum that follows from what the outbound pipeline's chunking stage reports one chunk holds (Decision 13). The default ceiling, 264 SURBs, is rounded up to whole batches; Bob's low threshold and Alice's top-up size are a quarter of it, rounded up to whole batches; the per-tag cap, the holding queue bound and the issue-rate cap are one ceiling's worth; the opener is 3 batches. The figures quoted throughout (264, 66) are their values at the standard MTU with today's chunking. A larger sphinx payload or another chunker then carries through without leaving any of them stale: at 10 SURBs per batch the ceiling becomes 270. The values that do not depend on it (the ceiling's 264, the opener's 3 batches, the top-up delay, the silence-push schedule, the idle timeout, the 60 s limit) are associated constants of the config structs.

Both sides compute from the same default ceiling, each from its own outbound pipeline, so Alice's and Bob's defaults stay in step for as long as their pipelines chunk alike, which they must anyway for one to reassemble what the other sends. A provider never sends a batch; the figure it computes is what a client chunking as it does would send.

### 22. Build order: the supply rules first, driven through a simulated link

Alice's supply logic and Bob's per-tag store are plain state with no I/O: they are driven by a tick and by what arrives. Once the sphinx-packet release of Decision 1 is under way they are the first code written here and, before any pipeline is touched, are exercised together in tests through a simulated link that loses, delays and reorders packets. The flows: the opener and the ramp to the ceiling; a download at 22% loss in both directions; a full holding queue at Bob; a lost batch and a lost status; an epoch change in the middle of a stream; a provider restart and an eviction; Alice offline and back; an idle conversation; a Bob who lies in his status.

The rules interact over time, and two paper reviews each found their most serious problem by tracing such a flow by hand. If a rule misbehaves here the fix is a constant or a few lines. The wire formats, the trait changes and the wiring into both pipelines follow.

### 23. The SDK's mapping is part of this change

Today the SDK refuses a message with reply SURBs and a reply to a sender tag over LP, and an LP application can only send plain data to a recipient. Once providers answer only through SURBs, an application built on the SDK could not be answered over LP at all, so the mapping lands with the change that removes the explicit-address path. Rejected: a follow-up change (no SDK-based application could be answered by a provider in between), and keeping the address path until then (two reply paths on LP meanwhile, and a removal the design settled postponed). The calls themselves are Decision 24.

### 24. The classic-shaped calls are mapped onto LP; LP's own calls are a follow-up

What this change has to deliver is an existing message sent over LP with SURBs. A client is either classic or LP for its lifetime. In client-core the LP input takes three kinds of message (plain data to a recipient; data in the conversation with a recipient; data to a sender tag), and the LP output is the received type of Decision 16: data together with the sender tag it carried, if any.

The input names its kind itself, apart from the outbound pipeline's options, which say only what the stages need: a recipient or a sender tag. The tick turns data in a conversation into her tagged data addressed to the recipient. Plain data carries neither a sender tag nor the sender's address, as classic's regular message does not: an address would tell every receiver who sent it, and a tag costs a conversation's supply and lets Bob link her messages, which one-way traffic has no use for. Rejected: a third destination in the pipeline's options, which every stage would handle as a recipient.

The SDK's classic-shaped calls are mapped onto these. `InputMessage::Regular` is plain data. `InputMessage::Anonymous` is data in the conversation with its recipient; its `reply_surbs` is ignored, since the opener is not set by the caller (Decision 9). `InputMessage::Reply` is data to a sender tag. A premade packet is still refused. What is received is a `ReconstructedMessage` carrying the sender tag for data from an Alice and no sender for a reply or plain data.

LP's own calls and types for applications were in the earlier design and are a follow-up, since nothing an existing application sends or receives needs them: LP-only methods on `MixnetClient` (send in the conversation with a recipient, send to a sender tag, read a received type that names the recipient who replied, close a conversation). When they come they go on the existing `MixnetClient` and fail on a legacy client; a separate LP client type was rejected, because everything built on `MixnetClient` would need porting. A field on `ReconstructedMessage` for the recipient who replied was rejected, because that type goes with the classic path.

### 25. The wire layout

All integers are big-endian, as the fragment header's are.

| Item | Layout | Size |
|---|---|---|
| Status | `available` u16, `wanted` u16, `batch_number` u32 | 8 bytes |
| SURB in a batch | sphinx header 348, payload key seed 16, first hop's node id u32 | 368 bytes |
| Batch | `epoch_id` u32, `key_rotation_id` u32, `batch_number` u32, then SURBs to the end of the message | 12 bytes + 368 each |
| Message | one byte for the type, then: plain data; or sender tag (16) and data; or sender tag (16) and a batch | 1, 17 or 29 bytes before the content |

A batch needs no count field: it is always the whole message (Decision 3), so the count is what remains divided by 368, and a remainder is refused. A chunk to a recipient is 2407 bytes at the standard MTU, of which today's chunking stage leaves 2399 for the message (its fragment header takes 7 and its padding marker 1). A batch message with 6 SURBs is 1 + 16 + 12 + 2208 = 2237 bytes, so 6 fit with 162 spare and a seventh does not. These figures illustrate the layout; the code takes the message size from the chunking stage (Decision 13).

u16 for `available` and `wanted` means a per-tag cap or queue above 65,535 would need a format change; the default is 264. A u32 batch number lasts about three years at the issue-rate cap's 44 batches a second, and a conversation ends with the client process. u32 counts in the status were rejected (4 more bytes in every reply packet for a range nothing needs).

The key rotation id stays in the batch although it follows from the epoch id by the rotation schedule (`(epoch_id - initial_epoch_id) / validity_epochs`): Bob holds no schedule, only a topology accessor with the current rotation id. Carrying it costs 4 of the spare bytes and matches the keys Alice used by construction, since she reads it from the snapshot she built the SURBs from. Inferring it would give both Bob-side pipelines a dependency on nym-api for the schedule and would rely on nym-api's epoch id, rotation id and keys agreeing across a rotation boundary; a wrong guess fails every reply from that batch.

### 26. One idle timeout, not yet a setting

The idle timeout is one epoch for every conversation in this change. Letting an application set it is a follow-up, and its shape is settled: one value per client, set in its config when the client is built, in the same section as the other supply values and marked as the one an application may set. A value per conversation, set by a call, was rejected: it would supply only the conversations that need it, at the price of another call in client-core and the SDK and a value kept per conversation. The cost of the single value is that an application needing one long-lived conversation keeps all of them supplied that long, a top-up per conversation per epoch.

### 27. The outbound tick is where the time and the epoch come from

Bob's store and Alice's supply state are plain state: they are told the time and the current epoch and read neither a clock nor topology (Decision 22). In the running client and provider the outbound tick tells them. The sender-tag arm of the ticked pipeline holds a topology accessor on both: on the first call of each tick that reaches the arm, it passes the tick's timestamp and the epoch the accessor shows to Bob's store. On a client the outbound tick tells Alice's supply state as well, on every tick (task 10.8).

The store keeps the latest epoch it was told and the time it first changed, which is what the backstop of rule 3 counts from (Decision 12). It is built in the epoch the view shows at start, and neither a client nor a provider starts without one: a node seeds the view of the providers it hosts, which always holds the node itself, before it starts them. Inbound workers file a batch against the epoch the store was last told, with the arrival time they are already given, and hold no topology of their own. On Alice's side a change of epoch seen by the tick restarts the levels and schedules the top-ups, the end of an overlap caps the counts, and recovery entries that have expired are dropped, right after the supply is told the epoch. A client reads the epoch when it starts and does not start without one; its tick reads it through the outbound pipeline's accessor, and a tick that finds the view empty, as after several failed refreshes, tells the supply nothing.

Rejected: giving both inbound pipelines a topology accessor of their own. The check at filing would then be against a fresh read instead of one up to a tick old, but topology would become a dependency of two more pipelines and the change of epoch would be observed in two places that have to agree on when it happened.

## Risks / Trade-offs

Accepted, with their size:

- [A Bob who under-reports] → held to the issue-rate cap: about 950,000 SURBs per conversation per epoch, for about 440 MB of her upstream, 1,320 key exchanges a second and about 250 MB of recovery entries (about 260 bytes each in memory at that count, measured on a map of the same layout: the identifier, five seeds, the sender tag naming the conversation and the epoch are 116 bytes, held in an 80-byte map slot whose table is half empty after its last doubling, with the seeds in an allocation of their own). The table's share, about 170 MB, stays allocated after the entries have expired. An honest full-speed download issues half as much on an exact timeline, but with the reordering of a real route it comes close to the same (about 200 a second at 22% loss in the simulated link, Decision 5).
- [A Bob who keeps replying is never idle] → he is supplied for as long as her client runs, about 475,000 SURBs and 220 MB of her upstream per epoch at a 2 s round trip on an exact timeline, and up to the under-reporting figures above with reordering, and every top-up shows him she is online. Nothing ends it in this change; the close is a follow-up.
- [Junk fragments] → replies share the reassembly forward traffic uses, with its 30-minute timeout and no limit per conversation, so what a Bob can park in her memory is bounded only by the SURBs he was issued: about 0.6 MB for one who reported truthfully (a ceiling's worth), about 1.1 GB for one who under-reports and trickles fragments of sets he never completes over the 30 minutes, and up to an epoch's hoard, about 2.3 GB, if he sends it in one burst. Forward traffic has the same exposure today from anyone who knows a client's address, with no SURB limit at all; replies extend it to peers who do not know it. The reassembly also sweeps every incomplete message on every fragment under one shared lock, so what is parked slows every fragment that arrives. The earlier design bounded it at about 164 MB; that bound now belongs to the reassembly's replacement (Follow-ups).
- [A burst aimed at Alice] → for a Bob who reported truthfully, about 264 packets, 330 during the overlap if he keeps both piles, plus what silence pushes add (about 370 per epoch for a Bob who never replies to an Alice who keeps sending). Bounded, not hidden, until cover traffic exists.
- [Stockpiling across epochs] → possible for as long as nodes accept the key rotation, until nodes check the layer of the next hop.
- [After Alice restarts] → a malicious Bob keeps the old SURBs he holds, undecryptable for her but still routed to her, until they stop routing.
- [Two colluding recipients of one client] → can match the moment her batches switch to a new epoch id, see her conversations stop and resume together, and, once the values are settings, match any she has changed from its default. With one reassembly shared by every conversation they can also split a message across their two conversations and learn, if her application visibly reacts to it, that both tags are one client. A client with a single conversation is not affected.
- [A flood of tiny tags] → anyone can file batches of one SURB under fresh sender tags at a provider. Once its store is full, each filing evicts one tag after a walk over all of them (about 1.46 M at the provider's cap). Requests from many tags with no SURBs leave replies waiting under each, and the holding queues walk every waiting tag on each tick and again for each packet held over their byte cap; the largest queue then loses, which can be an honest backlog. Tags left holding nothing (an empty batch, a batch of an epoch no longer live, a spent pile) are not counted by the cap and never evicted; they are forgotten as a client that has gone is, within about an epoch of their pile's cutoff (Decision 16).
- [Reflection through a provider] → Bob cannot see where a SURB leads, so a client can hand a provider SURBs that end at another client whose address it knows. Classic has the same property; anonymous clients are not exposed.

Costs for honest users:

- [Epoch change] → a steady stream with no backlog that needs more than Bob's threshold per round trip (above about 33 packets a second at 2 s) queues at Bob for up to about two round trips. Above about 95 packets a second at 2 s (about 1.8 Mbit/s) the tag's holding queue fills meanwhile and drops what arrives, once per epoch: 8 packets at 100 a second, 84 at 120, in the simulated link. Nothing on LP recovers them yet.
- [A first large reply] → the level reaches the ceiling one round trip after the first replies. Above about 85 packets a second at 2 s (about 1.6 Mbit/s) the tag's holding queue fills meanwhile and drops what arrives, once per conversation at its start: 18 packets at 90 a second, 138 at 120, in the simulated link. A single reply longer than the opener and the queue together (282 packets, about 660 KB) loses the rest at once; a client's own messages are at most 28 chunks, a provider's replies have no limit. Nothing on LP recovers them yet.
- [Silence pushes at a healthy Bob] → about 61 packets and 1,800 key exchanges per epoch while Alice simply had the last word; up to 5 packets and 150 key exchanges after every pause of more than 10 s.
- [A lagging Alice] → if her topology lags Bob's by more than the overlap, every batch she sends is past his cutoff on arrival and the conversation is dead until her refresh succeeds.
- [Traffic that starts at Bob's end] → for an idle conversation he holds no SURBs for, it waits until Alice next sends something.
- [The one-minute margin] → it covers two transits of up to 30 s each; at the maximum transit of about 40 s a few fallback replies sent just before Bob's cutoff can miss.
- [A provider restart] → it comes back holding no SURBs, so each of its clients waits 10 s or more for a silence push on its next request.
- [IPR payloads] → the IP packet router bundles packets into messages of at most 1,500 bytes, so a reply SURB carries about 63% of what it could. Not changed here.
- [A busy upload] → batch jobs share the pool's workers with her own data but are taken ahead of it, so a client whose upload keeps the workers busy builds replacements as soon as a worker is free. Only a burst beyond the batch queue is dropped, and repaired by a later status or a silence push.
- [A burst past the node] → a provider hands its node frames through a channel of 100 frames per provider the node hosts and drops what does not fit, and a client's release drops the same way when its sending channel is full; a dropped reply has already spent its SURB, so its message never completes. A batch landing at a provider that holds a long backlog releases it in one tick. Nothing short of backpressure or reliability prevents it, and LP has neither yet.
- [A silent client] → a gateway reaches a client only at the address its last data packet came from, so a client that has only listened cannot be reached, and one that stays silent may stop being reachable once that address or its NAT mapping goes stale; replies sent to it then are lost. Alice's own traffic in a conversation (her data, her batches, silence pushes) keeps her reachable while it lasts.
- [A Bob who lies in his status, under load] → his batch jobs are taken ahead of all her data, up to 44 a second per conversation, so a few such conversations can slow her sending to every recipient. Once the workers are saturated, batches take the same share of them as they would in one queue shared with data, and her data gets the rest; what taking them first adds is the wait of the data already queued.

## Follow-ups

Left out so that this change delivers one thing: an existing message sent over LP with SURBs, and kept supplied without the application doing anything. Where a decision above settles a follow-up's shape, it is named.

- **Reassembly on LP.** Whatever replaces today's chunking and reassembly has to keep conversations apart (chunks that arrived through different conversations never combine, with separate state for forward traffic), drop an incomplete message about 60 s after its last chunk, from the tick so that a quiet conversation is swept too and without walking every incomplete message on every fragment under one lock, and bound what one conversation can hold incomplete (the earlier design: one ceiling's worth, oldest dropped first). A provider has no inbound tick and would sweep on insert. The forward path's routing security reads each chunk back as a nym-sphinx fragment for its route seed and its monitoring; the replacement has to give it those another way. (Decision 17, Risks.)
- **An explicit close.** A call of the client, and with it an SDK method, that closes the conversation with a recipient; the inbound side then drops a closed conversation's reply at the identifier lookup, before unsealing. The supply state already has the close (`close_conversation`, `is_closed`) and its flows are tested through the simulated link. (Decision 11.)
- **LP's own calls and types for applications**, among them a received type that names the recipient who replied, which the conversation's handle already gives without a lock. (Decisions 16 and 24.)
- **Settings.** Alice's values in a section of the client's debug config, the idle timeout as the one an application may set, Bob's as hidden nym-node settings carried to an embedded provider and in a client's debug config. The config structs the state takes are already there; what is missing is reading them from a config, and the reader has to refuse a batch size of 0 and a silence-push run of 0. It also has to keep the relations the code relies on: Alice's top-up delay, Bob's cutoff for an older pile and two transits within the overlap and its minute (today a 5-minute delay, a 5-minute cutoff and two transits of up to 30 s fill the 11 minutes exactly); the per-tag cap at least the top-up size and at most 65,535, where the status saturates; and an issue-rate cap and a ceiling of at least one batch, below which the level never rises. (Decisions 21 and 26.)
- **A keepalive on the LP data path.** A client that sends on its data socket right after registering and while it is idle, so that its gateway can always reach it (Risks, "A silent client"). Until then an application has to send first, as the `lp_surb_reply` example does.

## Migration Plan

- No stored data changes shape: nothing of this change is saved on either side.
- LP clients and the nodes hosting providers are upgraded together, since the content of an LP payload changes and providers stop answering by address. There is no compatibility window: nothing running LP data today has to keep working across the upgrade, so no version marker is added and the explicit-address path is removed outright. Anything left on the old build stops exchanging LP data with upgraded peers at once.
- That holds only until the providers on LP are in a release; from then on clients and nodes upgrade apart. A change to what an LP payload carries end to end lands before that release or brings its own cut-over, since an old client reads the first bytes of a reply in a new layout as a status.
- Rollback is reverting the change.

## Open Questions

1. Settled: the application-facing calls are Decision 24 and the idle timeout Decision 26. The numbering below is kept because the tasks refer to it.
2. Settled: the wire layout is Decision 25.
3. Settled: nothing is saved in this change (Decision 19).
4. Settled: no compatibility window; clients and nodes move together (Migration Plan).
5. Settled: the sphinx-packet patch release is the first group of tasks of this change (Decision 1).
6. Settled: the comment on nym-kcp's untuned defaults went in with this change (`common/nym-kcp/src/session.rs`).
7. Settled: a batch never rides on a data message (Decision 3).
