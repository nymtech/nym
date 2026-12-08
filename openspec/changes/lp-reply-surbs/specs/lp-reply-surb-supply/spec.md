## ADDED Requirements

### Requirement: A conversation is a recipient, with one sender tag for the life of the client process

Alice SHALL keep exactly one sender tag per recipient she writes to with reply SURBs, from her first such message to that recipient until the client process ends. A conversation is that recipient. Sender tags MUST NOT be saved: a restarted client uses new tags. Every count, level and limit of this spec is kept per conversation and MUST NOT be shared across recipients.

A shared count would let two recipients working together link her tags, by holding back SURBs on one and watching what arrives on the other.

#### Scenario: One tag per recipient
- **WHEN** Alice sends two messages with reply SURBs to the same recipient, an hour apart
- **THEN** both carry the same sender tag

#### Scenario: Recipients get different tags
- **WHEN** Alice writes to two recipients
- **THEN** each sees a different sender tag

#### Scenario: A restart starts fresh tags
- **WHEN** Alice's client restarts and writes to a recipient it wrote to before
- **THEN** the message carries a new sender tag

### Requirement: Alice keeps recovery material for every SURB she issues until it is used or expires

For every SURB she issues, Alice SHALL keep its recovery material, found by the SURB's identifier, together with the conversation it belongs to and the epoch it was built in. It is kept in memory only. An entry MUST be taken out when a reply carrying its identifier arrives, so that a SURB's reply is recovered at most once, and MUST be dropped, and the SURB no longer counted, at the end of the SURB's epoch plus the overlap plus one minute. The minute is for replies still in transit when Bob stops using the old epoch's SURBs.

A reply whose identifier has no entry (expired, already used, or never issued) MUST be dropped.

#### Scenario: A SURB is used once
- **WHEN** two packets arrive carrying the same identifier
- **THEN** the first is recovered and the second is dropped

#### Scenario: Recovery material outlives its epoch by the overlap and a minute
- **WHEN** a reply built with an old-epoch SURB arrives 5 minutes after Alice's topology moved to the new epoch, and another arrives 15 minutes after
- **THEN** the first is recovered and the second is dropped

#### Scenario: Nothing survives a restart
- **WHEN** a reply built with a SURB issued before a restart arrives after it
- **THEN** it is dropped

### Requirement: Alice's count of what Bob holds is set from every status

Alice SHALL keep her own count per conversation of the SURBs Bob holds or is about to receive. On every status she MUST set the count to the status's `available` plus the SURBs in the batches she has issued with a number above the status's `batch_number`, whether that raises or lowers it. Between statuses the count moves with what she issues and what is redeemed. There is no allowance and no timer on these corrections: Bob's status is trusted.

She MUST apply every status as it arrives and MUST NOT try to decide which of two statuses is newer. Setting the count changes the count only: the recovery entries of SURBs a status no longer accounts for stay until they expire, since the status is a number and does not say which SURBs it covers. When an epoch's overlap ends, the count MUST be capped at the unredeemed SURBs of the epochs still alive.

Batches MUST be numbered consecutively per conversation and each MUST hold the batch size, so that the SURBs in batches above a status's `batch_number` follow from her next batch number and no record of batches is kept. Issuing and applying a status MUST each run wholly under one lock per conversation, and a status MUST be applied against her next batch number as it stands under that lock, so that neither can undo the other.

Trusting the status is what keeps an honest conversation supplied under loss: at 22% loss in each direction Alice has to issue 1.64 SURBs for every reply she receives, and any fixed allowance for write-offs runs out.

#### Scenario: A lost batch is written off by the next status
- **WHEN** batch 7 is lost, batch 8 arrives, and a status reports batch number 8
- **THEN** her count no longer includes batch 7's SURBs

#### Scenario: A batch still travelling stays counted
- **WHEN** a status reports batch number 8 while batches 9 and 10 are on their way
- **THEN** her count is the status's `available` plus the SURBs of batches 9 and 10

#### Scenario: A lost reply is repaired
- **WHEN** a reply is lost and the next one arrives
- **THEN** her count equals what that reply's status reports plus the batches above its batch number

#### Scenario: A restarted Bob is refilled
- **WHEN** Bob lost everything he held and his first reply after that reports the few SURBs of a silence push
- **THEN** her count drops to match and she issues up to her level

#### Scenario: A write-off keeps the recovery entries
- **WHEN** a status lowers her count
- **THEN** no recovery entry is deleted because of it

#### Scenario: Old epochs leave the count when their overlap ends
- **WHEN** an epoch's overlap plus one minute has passed with no status since
- **THEN** her count is no higher than the unredeemed SURBs she issued in the epochs still alive

### Requirement: Alice issues to a level

Alice SHALL keep a level per conversation: the stock she aims to keep at Bob. The level starts at the opener's size, restarts at the top-up size when her topology moves to a new epoch, is raised to the status's `available` plus `wanted` whenever a status asks for more (its `wanted` is above zero) and that is higher, up to the ceiling, and MUST NOT go down within an epoch. A status that asks for nothing MUST leave the level alone, whatever it reports as `available`: what the silence pushes put at Bob beyond the level is not a stock to keep there. Whenever her count is at least one batch below the level she SHALL issue whole batches to close the gap.

A replacement batch for every batch's worth of replies and the repair after a loss both follow from that one rule.

#### Scenario: Replies are replaced a batch at a time
- **WHEN** her count falls a full batch below the level
- **THEN** she issues one batch

#### Scenario: A status that asks for more raises the level
- **WHEN** a status reports `available` 10 and `wanted` 120 while the level is 66
- **THEN** the level becomes 130 and she issues batches up to it

#### Scenario: A status that asks for nothing leaves the level alone
- **WHEN** a status reports `available` 96 and `wanted` 0 while the level is 66, Bob holding the SURBs of a run of silence pushes
- **THEN** the level stays 66

#### Scenario: The level does not fall within an epoch
- **WHEN** the level is 264 and later statuses report `wanted` 0
- **THEN** the level stays 264 until her topology moves to a new epoch

#### Scenario: The level restarts with the epoch
- **WHEN** her topology moves to a new epoch
- **THEN** the level is the top-up size

### Requirement: A ceiling per conversation limits replacements

The level MUST NOT exceed the ceiling, so Alice issues no replacements and serves no `wanted` past it. The default ceiling is the LP receive window of 256 plus one batch, rounded up to whole batches: 264 SURBs, 44 batches. The epoch top-up and the silence pushes are outside the ceiling.

The ceiling bounds what a Bob who reports truthfully holds. It does not bound one who under-reports; the issue-rate cap does.

#### Scenario: The level stops at the ceiling
- **WHEN** a status reports `available` 200 and `wanted` 300
- **THEN** the level is 264

#### Scenario: The top-up ignores the ceiling
- **WHEN** her count is 264 and an epoch top-up is due
- **THEN** the top-up is sent

### Requirement: At most one ceiling's worth is issued to a conversation per second

What the level rule issues to one conversation SHALL be at most one ceiling's worth of SURBs (264 by default) in each one-second window; a new window starts at the first tick a second or more after the previous one started. Batches beyond that MUST wait and be issued later: they are delayed, never dropped. The opener is issued through the level rule and counts against the cap; the epoch top-up and the silence pushes are not counted against it.

Across the boundary between two windows up to two ceilings' worth can go out within one second; the long-run rate, which is what bounds a lying Bob, is the same.

The cap is what bounds a Bob who lies in his status: he controls the batch number as well as the amount, so without it every reply packet of his could draw a full ceiling.

#### Scenario: The ramp from the opener fits
- **WHEN** the first status of a conversation raises the level from 18 to 264
- **THEN** the batches that close the gap are issued at once

#### Scenario: Repeated claims of an empty stock are held to the cap
- **WHEN** ten statuses within one window each report `available` 0 and the latest batch number
- **THEN** no more than 264 SURBs are issued to that conversation in that window

#### Scenario: What the cap holds back is issued later
- **WHEN** the gap to the level is larger than the cap allows in this window
- **THEN** the remaining batches are issued in the following windows without a new status being needed

### Requirement: A conversation starts with an opener

When a conversation becomes active (Alice's first message to a recipient, or her first after an idle timeout or a close), she SHALL raise its level to at least the opener, 3 batches (18 SURBs) by default, and the level rule then issues what her count lacks up to the level: the whole opener for a new conversation, less or nothing when her count already covers the level, and more than the opener when the level is already above it, as it is once an epoch change has restarted it at the top-up size. The opener is one of her supply values; the code that opens a conversation does not set it.

#### Scenario: The first message brings an opener
- **WHEN** Alice sends her first message with reply SURBs to a recipient
- **THEN** 3 batches are sent to that recipient with it

#### Scenario: Reopening sends only what the count lacks
- **WHEN** Alice writes again to a recipient whose conversation she closed while her count still covers her level
- **THEN** no batch is sent with the message and the level is at least the opener

### Requirement: Each active conversation gets a top-up once per epoch

When her topology moves to a new epoch, Alice SHALL send each active conversation one top-up of new-epoch SURBs, of at least Bob's low threshold in size (66 SURBs by default), after a delay drawn uniformly at random between 0 and 5 minutes for that conversation. The top-up MUST be sent whatever her count says. From the moment her topology shows the new epoch, every batch she builds is of the new epoch.

The top-up is outside the ceiling because a stock that ramped to the ceiling in the old epoch is still counted through the overlap, and without the top-up Bob's new pile would never reach his threshold. The delay keeps her idle conversations from all moving at the one moment her topology refreshes.

#### Scenario: A full count does not block the top-up
- **WHEN** a conversation's count is at the ceiling at an epoch change
- **THEN** its top-up is still sent, within 5 minutes

#### Scenario: Conversations are topped up at different moments
- **WHEN** two idle but active conversations see the same epoch change
- **THEN** each top-up is sent after its own randomly drawn delay

#### Scenario: An inactive conversation gets no top-up
- **WHEN** a conversation has passed its idle timeout
- **THEN** no top-up is sent to it

### Requirement: Alice pushes SURBs on silence

A Bob with no SURBs cannot send a status, so Alice SHALL push SURBs without one in two cases.

While she has sent data in a conversation that no reply has followed, she MUST wait 10 s from the first such data, which later data does not restart, and push a single batch, then push a single batch after waits that double up to 60 s, until a reply arrives.

When replies were arriving and then stop, she MUST send a run of single-batch pushes (5 by default: after 10, 20, 40, 60 and 60 s) and then stop.

Any reply resets both. A conversation with no recent replies and no unanswered data sends nothing extra. Silence pushes MUST go out whatever her count says and are outside the ceiling and the issue-rate cap, because after a restart at Bob her count says he is full. An inactive or closed conversation is not pushed to.

Every push is a single batch: a push only has to let Bob speak, and one batch is enough for him to reply with a current status, which she refills from.

#### Scenario: Unanswered data brings a push after 10 s
- **WHEN** Alice sends data and no reply arrives for 10 s
- **THEN** she pushes one batch

#### Scenario: Later data does not delay the push
- **WHEN** Alice sends data every 5 s and no reply arrives
- **THEN** she pushes one batch 10 s after the first of them

#### Scenario: Repeats are single batches at doubling waits
- **WHEN** still no reply arrives
- **THEN** she pushes one batch 20 s later, one 40 s after that, and one every 60 s from then on

#### Scenario: A reply stops the pushes
- **WHEN** a reply arrives
- **THEN** no further push is sent until one of the two cases holds again

#### Scenario: Replies that stop bring a run of five
- **WHEN** replies were arriving and none has arrived for 10 s, and Alice has no unanswered data
- **THEN** she pushes one batch then, and one more after 20, 40, 60 and 60 s, and nothing after that

#### Scenario: A push ignores a full count
- **WHEN** her count is at the ceiling and a push is due
- **THEN** the push is sent

### Requirement: A conversation is supplied only while it is active

A conversation is active while application data was sent to its recipient, or a reply packet from it was recovered, within the idle timeout; a packet counts whether or not its message completes. The default idle timeout is one epoch. An application MUST be able to set it, as one value for all of a client's conversations, in the client's config when the client is built. After the timeout Alice SHALL issue nothing to that conversation: no replacements, no top-ups and no silence pushes. Outstanding SURBs expire on their own and the sender tag is kept.

An idle conversation becomes active again with her next message to the recipient, which is supplied up to her level again, at least an opener, or with a reply from Bob while he still holds a live SURB.

Bob's replies count as activity so that a stream where only Bob sends is not cut off by the timeout.

#### Scenario: An idle conversation is not supplied
- **WHEN** neither side has sent in a conversation for the idle timeout
- **THEN** no batch of any kind is sent to it, including at the next epoch change

#### Scenario: Her next message is supplied up to her level again
- **WHEN** Alice writes to the recipient of a conversation idle across an epoch change, so that the end of the overlap has brought her count to zero
- **THEN** the message carries the same sender tag and batches up to her level, which the epoch change restarted at the top-up size, are sent with it

#### Scenario: A stream from Bob keeps the conversation active
- **WHEN** only Bob has sent for longer than the idle timeout, with no pause that long
- **THEN** the conversation is still supplied

### Requirement: An explicit close ends supply at once and drops later replies

An application MUST be able to close a conversation. From the close on Alice SHALL issue nothing to that recipient, and a reply that arrives on one of his remaining SURBs MUST be dropped when its identifier is looked up: its recovery entry is deleted, it is not unsealed, it is not delivered, and it does not reopen the conversation. Only her next message to that recipient opens the conversation again, with the same sender tag and its level raised to at least the opener.

Because Bob's own replies count as activity, the close is the only thing that ends the supply of a Bob who keeps replying.

#### Scenario: A reply after a close is dropped
- **WHEN** Bob replies on a SURB he still holds after the application closed the conversation
- **THEN** nothing is delivered to the application and no batch is issued

#### Scenario: A close stops everything at once
- **WHEN** a conversation is closed while a silence push and an epoch top-up are pending
- **THEN** neither is sent

#### Scenario: Writing again reopens it
- **WHEN** Alice sends a message to the recipient of a closed conversation
- **THEN** supply resumes from a level of at least the opener and his replies are delivered again

### Requirement: A reply is recognised by its identifier and handled within its conversation

Alice SHALL process an arriving packet with her sphinx key as for any packet. An all-zero identifier marks a forward packet, which takes the existing path. A non-zero identifier's entry MUST be taken out of the recovery store. An unknown one drops the packet. One that belongs to a closed conversation is handled as the close requirement says. Otherwise she MUST recover the plaintext with the recovery material, read the status from the front of the plaintext and apply it to the conversation the entry names, and only then reassemble the fragment.

Reassembly MUST be per conversation: fragments that arrived through different conversations never combine, and there is a separate reassembly for forward traffic. A completed reply SHALL be delivered to the application together with the recipient who sent it.

A client that never builds SURBs, as a service provider does not, MUST drop a packet with a non-zero identifier.

#### Scenario: A forward packet is unaffected
- **WHEN** a packet with an all-zero identifier arrives
- **THEN** it is handled as before this change

#### Scenario: The application learns who replied
- **WHEN** a reply completes a message
- **THEN** the message is delivered together with the recipient of the conversation its SURBs belong to

#### Scenario: Two conversations never share a message
- **WHEN** two fragments carrying the same fragment-set id arrive through SURBs of two different conversations
- **THEN** they are not combined into one message

### Requirement: Incomplete fragment sets on LP are short-lived and limited per conversation

On LP an incomplete fragment set SHALL be dropped once about 60 s have passed since its last fragment, instead of the 30 minutes of the classic path: LP does not retransmit, so nothing arrives after the maximum transit of about 40 s. The client MUST drop stale sets from a periodic sweep on its tick, about once a second, over every conversation's reassembly and the forward one, so that a conversation which has gone quiet is swept too. The classic path's timeout MUST NOT change.

Each conversation SHALL keep at most one ceiling's worth (264 by default) of incomplete sets. When a new set would exceed that, the oldest MUST be dropped. The limit does not apply to the reassembly of forward traffic.

An honest conversation never has more live sets than packets in flight, and under loss the dead sets are the oldest, so the limit only shortens the timeout under pressure. It is what bounds the junk a malicious Bob can park in Alice's memory.

#### Scenario: A quiet conversation is swept
- **WHEN** a conversation receives one fragment of a three-fragment reply and then nothing more
- **THEN** that fragment is dropped about 60 s later without any further packet arriving in that conversation

#### Scenario: The oldest set gives way
- **WHEN** a conversation holds 264 incomplete sets and a fragment opening another arrives
- **THEN** the oldest set is dropped and the new one is kept

#### Scenario: Forward traffic is not limited by the per-conversation maximum
- **WHEN** more than 264 incomplete sets of forward traffic are waiting
- **THEN** none is dropped before its timeout

### Requirement: Building batches does not wait behind the client's own data

Batches are produced by Alice's supply logic, not by the application. Building one SHALL NOT be delayed or dropped because of data the client is sending: batch building is taken before data wherever the two wait for the same workers.

A batch that could not be built or sent (no route, no topology, no gateway session, or no room to queue it) stays in her count. Bob is then refilled once a later batch is reported by a status, or by a silence push.

#### Scenario: A busy upload does not starve the download
- **WHEN** the client's outbound workers are saturated with data and a replacement batch is due
- **THEN** the batch is built before the waiting data

### Requirement: Alice's supply values are not ordinary settings

The ceiling, the issue-rate cap, the opener, the top-up size and its delay, the silence-push schedule and the batch size SHALL be changeable only through their own section of the client's debug config, and are meant for experiments. A non-default value is visible to Bob and is the same for every recipient, so it can link her tags. The idle timeout is the exception: an application MAY set it, and a non-default one is just as visible.

The defaults MUST be computed and not written as numbers: the ceiling from LP's receive window (256) plus one batch, rounded up to whole batches, with the batch size that follows from the chunk size; the top-up size as a quarter of the ceiling; the issue-rate cap and the per-conversation limit on incomplete sets as one ceiling's worth. The table gives their values at the standard MTU.

| Value | Default |
|---|---|
| Ceiling | 264 SURBs (44 batches) |
| Issue-rate cap | one ceiling's worth per conversation per second |
| Opener | 3 batches |
| Epoch top-up | 66 SURBs (11 batches), after a uniform delay of 0 to 5 minutes |
| Silence push, unanswered data | one batch after 10 s, then one at waits doubling to 60 s |
| Silence push, replies stopped | 5 single batches after 10, 20, 40, 60 and 60 s |
| Idle timeout | one epoch |

#### Scenario: Defaults apply without configuration
- **WHEN** a client starts with no section for these values in its config
- **THEN** the defaults of the table are used

#### Scenario: The defaults follow the batch size
- **WHEN** a larger sphinx payload makes a batch hold 10 SURBs
- **THEN** the default ceiling is 270 SURBs (27 batches) and the values defined from it change with it

#### Scenario: An application sets the idle timeout
- **WHEN** an application sets the idle timeout to four epochs
- **THEN** its conversations stay supplied through four epochs without data either way
