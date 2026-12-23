# lp-reply-surb-store Specification

## Purpose
Bob's side of reply SURBs on LP: the per-tag store with one pile per epoch and the rules for using and dropping piles, taking a SURB per reply packet and writing the status, the holding queue, the per-tag cap and the store's byte cap with its drop order, held SURBs living in memory only, how his values get their defaults, and service providers on LP answering only through SURBs.
## Requirements
### Requirement: NYM-REQ-00600 — Bob files SURBs per sender tag, one pile per epoch

Bob SHALL keep the SURBs he receives in a store keyed by the sender tag they arrived with, and within a tag in one pile per epoch id. For each tag he MUST remember the highest batch number he has received, for as long as he holds a pile for the tag. One implementation of the store SHALL serve an LP client that replies to other clients and a service provider's LP pipeline.

A batch whose epoch id is more than one above the epoch Bob knows from his own topology MUST be refused: a made-up far-future id would otherwise displace every pile he holds. The store starts in the epoch his topology shows as he starts, and with none he does not start.

#### Scenario: SURBs are filed under their tag and epoch
- **WHEN** two batches arrive for one tag, built in two epochs
- **THEN** the tag has two piles, one per epoch

#### Scenario: The highest batch number is remembered
- **WHEN** batch 9 arrives and then batch 8, which had been overtaken
- **THEN** the tag's highest batch number is 9 and the SURBs of both batches are filed

#### Scenario: A far-future epoch is refused
- **WHEN** a batch names an epoch two above the one Bob's topology shows
- **THEN** none of its SURBs are filed

### Requirement: NYM-REQ-00601 — Bob uses the newest pile first and gives up older piles by four rules

For each tag Bob SHALL:

1. take SURBs from the newest epoch's pile first;
2. keep no older pile while the newest holds his low threshold or more; while it holds less, keep older piles as a fallback, including old-epoch SURBs that arrive late;
3. stop using the tag's older piles 5 minutes after the first batch of a newer epoch arrives on that tag, and in any case one overlap after his own topology first shows the newer epoch. After that cutoff an older-epoch batch MUST be dropped on arrival;
4. accept epoch ids only up to his known epoch plus one, as the filing requirement says.

The low threshold is a quarter of the default ceiling by default: 66 SURBs.

The cutoff of rule 3 follows Alice's batches because her clock decides when the recovery material goes: a newer-epoch batch can only have been built after she switched, and her top-up arrives within 5 minutes of that. A provider's own topology can lag hers by about 15 minutes, so on his own clock alone he would reply with SURBs she can no longer read.

A pile these rules no longer let him use SHALL be dropped when its tag next files a batch or has a SURB taken, and for every tag when his own topology shows a newer epoch. A tag that walk leaves with no pile is forgotten, so a client that has gone costs him nothing once its epochs have passed.

#### Scenario: The newest pile is spent first
- **WHEN** a tag has a pile of the old epoch and a pile of the new one, and a reply is sent
- **THEN** the SURB comes from the new epoch's pile

#### Scenario: The old pile goes once the new one is at the threshold
- **WHEN** the new epoch's pile reaches the low threshold
- **THEN** the tag's older piles are dropped

#### Scenario: The old pile is the fallback below the threshold
- **WHEN** the new epoch's pile is empty and the old pile still holds SURBs within the cutoff
- **THEN** a reply is sent with a SURB of the old pile

#### Scenario: Late old-epoch SURBs follow the same rule
- **WHEN** an old-epoch batch arrives before the cutoff
- **THEN** it is filed if the newest pile is below the threshold and dropped if it is not

#### Scenario: The cutoff follows the first newer batch
- **WHEN** 5 minutes have passed since the first newer-epoch batch arrived on a tag
- **THEN** the tag's older piles are no longer used, even if the newest pile is empty

#### Scenario: The cutoff comes anyway
- **WHEN** no newer-epoch batch has arrived on a tag and one overlap has passed since Bob's own topology showed the newer epoch
- **THEN** the tag's older piles are no longer used

#### Scenario: A newer epoch clears what no tag uses
- **WHEN** Bob's topology shows a newer epoch, one tag holds only a pile past its cutoff and another has spent a pile that is still within it
- **THEN** the first tag's pile is dropped and the tag forgotten, and the second tag keeps its pile and its highest batch number

### Requirement: NYM-REQ-00602 — One SURB is taken per emitted reply packet, behind reliability and in front of obfuscation

Bob SHALL take SURBs one per reply packet at the payload framing stage of his outbound pipeline, which sits behind the reliability stage and in front of the obfuscation stage, not per message when it is handed in. A packet whose SURB is taken carries it to the routing security stage, which builds the sphinx packet with it. A packet past the payload framing stage MUST NOT be without its SURB, and a packet dropped on the way takes its SURB with it. The link frame that carries the reply names the SURB's stored node id as its next hop and the key rotation of the SURB's pile, taken from the batch that started it, which is the rotation every batch of that epoch names; Bob holds no rotation schedule.

Behind the reliability stage, so that anything a later reliability layer emits by itself, a retransmission or an acknowledgement, takes a SURB as any other packet does. The reliability stage itself knows nothing of SURBs. In front of the obfuscation stage, so that no packet is withheld or let in past obfuscation: a packet that has to wait for a SURB waits before obfuscation has seen it.

#### Scenario: A reply of several chunks takes a SURB per chunk
- **WHEN** Bob replies with a message of three chunks
- **THEN** three SURBs are taken, one as each packet passes the payload framing stage

#### Scenario: A released packet passes obfuscation
- **WHEN** a reply packet that waited for a SURB is released
- **THEN** it passes the obfuscation stage as a new packet does

#### Scenario: The rotation comes from the batch
- **WHEN** a reply is built with a SURB from a batch that named key rotation 41
- **THEN** the frame carrying it names rotation 41's key

### Requirement: NYM-REQ-00603 — Bob's status says what he holds, what he wants and the highest batch he has received

The status Bob writes with each taken SURB (see `lp-reply-surbs`) SHALL report `available`, the SURBs he holds for the tag across the piles he will still use once that SURB is taken; `batch_number`, the highest batch number he has received for the tag; and `wanted`, his shortfall: the packets waiting for the tag plus what brings his stock back to the low threshold.

`available` MUST NOT count a pile he will no longer use. `available + wanted` MUST NOT exceed his own per-tag cap, so that Alice never aims at more than he will keep.

#### Scenario: A comfortable stock wants nothing
- **WHEN** Bob holds 200 SURBs for a tag and no packet is waiting
- **THEN** the status reports `wanted` 0

#### Scenario: A backlog is asked for
- **WHEN** Bob holds 10 SURBs for a tag after the take and 40 packets are waiting
- **THEN** the status reports `available` 10 and `wanted` 96

#### Scenario: What he asks for stops at his cap
- **WHEN** Bob holds 1 SURB for a tag after the take, 264 packets are waiting and his per-tag cap is 264
- **THEN** the status reports `available` 1 and `wanted` 263

#### Scenario: A pile past its cutoff is not reported
- **WHEN** a tag's old pile is past the cutoff and its new pile holds 12
- **THEN** the status reports `available` 12

### Requirement: NYM-REQ-00604 — A reply packet with no SURB waits in a queue of its tag

A reply packet for which no SURB is available SHALL wait in a holding queue kept for its tag, and be sent, in order, when a batch for that tag arrives. A packet MUST NOT overtake those already waiting for its tag. The queue is bounded, 264 packets by default. When it is full, new packets for that tag MUST be dropped; a full queue MUST NOT hold up the input, which every tag shares. A held packet MUST be dropped once it has waited 60 s.

The holding queues are kept by the payload framing stage that holds the packets, not by the store, and the store is told how many packets wait for a tag when a SURB is taken for it. Evicting a tag's pile from the store leaves its waiting packets to their 60 s limit.

One conversation without SURBs must not stall every client of a provider, which is why a full queue drops instead of pushing back. The 60 s limit is what ends the queue of a client that has gone, and keeps a returning one from being sent anything older.

#### Scenario: A new packet does not overtake those waiting
- **WHEN** a packet is waiting for a tag, a batch arrives for it, and another reply packet for the tag comes before the waiting one is released
- **THEN** the waiting packet is sent first

#### Scenario: A held packet goes out when a batch lands
- **WHEN** three reply packets are waiting for a tag and a batch arrives for it
- **THEN** the three are sent in the order they were queued

#### Scenario: A full queue drops and other tags carry on
- **WHEN** one tag's queue is full and replies keep arriving for it and for another tag that has SURBs
- **THEN** the first tag's new packets are dropped and the other tag's replies are sent without delay

#### Scenario: A packet is not held for more than a minute
- **WHEN** a reply packet has waited 60 s for a SURB
- **THEN** it is dropped

### Requirement: NYM-REQ-00605 — Bob holds at most a cap per tag

Bob SHALL hold at most his per-tag cap of SURBs for one tag: 264 by default. SURBs beyond the cap MUST be dropped, from the oldest pile first. The cap MUST be at least the size of Alice's epoch top-up, since that is where her level restarts each epoch.

#### Scenario: Excess is dropped from the oldest pile
- **WHEN** a tag holds 250 old-epoch SURBs and 30 of the new epoch arrive
- **THEN** the tag holds 264, the new 30 among them

### Requirement: NYM-REQ-00606 — The store's piles and the holding queues each have a byte cap

A store SHALL have a byte cap over the SURBs in its piles, and the holding queues of a payload framing stage SHALL have a byte cap of their own over the packets waiting in them. Whoever builds each passes its cap in: 512 MiB for each embedded service provider and 64 MiB for a client, the same values for both caps. When the store is over its cap, the whole pile of the least recently active tag among those holding SURBs MUST be evicted. When the queues are over their cap, waiting packets MUST be dropped from the tag holding the most.

Keeping the two apart means a flood of queued replies can never cost another client its SURBs. A provider can hold up to both caps, 1 GiB together, and a node running two providers twice that again, since each has its own store and queues.

#### Scenario: A queue flood costs no SURBs
- **WHEN** the holding queues are over their cap
- **THEN** packets are dropped from the tag with the largest queue, and no pile is evicted

#### Scenario: The least recently active tag is evicted
- **WHEN** a store is over its cap
- **THEN** the pile of the least recently active tag holding SURBs is dropped whole

### Requirement: NYM-REQ-00607 — Held SURBs live in memory only

A store SHALL keep its piles, and a payload framing stage its holding queues, in memory only, for a client and for a service provider alike. Nothing of a store is written to disk, so a Bob that restarts holds no SURBs for anyone.

A restarted provider does not need its old SURBs to recover: a client's next request waits in the provider's holding queue, the client's silence push arrives about 10 s later, and the first reply's status brings a refill. Keeping a provider's SURBs across a restart is left to a later change.

#### Scenario: A store is empty after a restart
- **WHEN** a provider that holds SURBs for a tag restarts
- **THEN** its store holds nothing for that tag

#### Scenario: A client is served again after its provider restarts
- **WHEN** a client sends a request to a provider that has just restarted, and pushes a batch when no reply follows
- **THEN** the provider answers the waiting request with the pushed SURBs, and its status reports only what it holds now

### Requirement: NYM-REQ-00608 — Bob's values are computed defaults

The per-tag cap, the low threshold, the queue bound, the 60 s limit on a held packet and the two byte caps SHALL take their defaults, for an embedded service provider and for a client alike. None is a setting.

The defaults MUST be computed, when the client or provider starts, from the same source Alice's are (the default ceiling and the batch size, see `lp-reply-surb-supply`), so that the two sides agree without configuration: the per-tag cap and the queue bound are one default ceiling's worth, and the low threshold a quarter of it. The batch size is the one that follows from the room the side's own outbound pipeline reports for the content of a batch's frame; a provider sends no batch, and takes the figure a client with a pipeline like its own would send. The table gives their values at the standard MTU.

| Value | Default |
|---|---|
| Per-tag cap | 264 SURBs |
| Low threshold | 66 SURBs |
| Holding queue | 264 packets per tag, each held at most 60 s |
| Store byte cap | 512 MiB per embedded provider, 64 MiB for a client |
| Holding queues byte cap | 512 MiB per embedded provider, 64 MiB for a client |

#### Scenario: The defaults are in force
- **WHEN** a node starts at the standard MTU
- **THEN** each of its providers' stores and holding queues uses the values of the table

### Requirement: NYM-REQ-00609 — Service providers on LP answer only through SURBs

A request that reaches a service provider over LP SHALL be delivered to it together with the sender tag it carried, and the provider SHALL reply to that tag through the SURBs held for it. A provider MUST NOT reply over LP to an address named in a request: the explicit-address reply path is removed. A request that carried no sender tag cannot be answered over LP.

An LP client that replies to another client does so the same way: data it receives from Alice is delivered with her sender tag, and a message addressed to that tag is sent with her SURBs.

#### Scenario: A request arrives with its sender tag
- **WHEN** an anonymous client's request reaches the IP packet router over LP
- **THEN** the router receives the request and the client's sender tag

#### Scenario: The reply goes through a SURB
- **WHEN** the provider answers that request
- **THEN** each reply packet is built with one of the SURBs held for that tag

#### Scenario: A named return address is not used
- **WHEN** a network requester request over LP names a return address
- **THEN** the provider does not send its reply to that address

