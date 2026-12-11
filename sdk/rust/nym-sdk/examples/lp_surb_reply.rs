//! Two clients over the Lewes Protocol (LP), one answering the other through reply SURBs.
//!
//! Alice writes to Bob without telling him her address: her client sends her sender tag with each
//! message and keeps Bob supplied with reply SURBs, which he answers through. The first reply is
//! larger than her opening batches carry, so it also waits for the batches that the statuses on
//! Bob's replies ask her for. Alice asks several times and prints how long each reply took to come
//! back whole.
//!
//! An LP client cannot be reached until it has sent something: its gateway delivers to it only at
//! the UDP address its last data packet came from, and registering, which goes over TCP, does not
//! count. Nothing on the LP path sends on its own yet (no keepalive, no cover traffic), so Bob, who
//! would otherwise only listen, first sends himself a message, which need only reach his gateway.
//! For the same reason a client that stays silent for long may stop being reachable, once that
//! address or the NAT mapping in front of it goes stale.
//!
//! Packets can be lost on the way: through a mix that refuses LP connections, or on a hop whose LP
//! session is still being set up. Name a gateway (its identity key) that `lp_self_send` gets a
//! message back through; Bob uses Alice's unless given his own, and with none named each gets a
//! random one.
//!
//! ```sh
//! cargo run --example lp_surb_reply -- sandbox <alice-gateway> [<bob-gateway>]
//! cargo run --example lp_surb_reply -- mainnet <alice-gateway> [<bob-gateway>]
//! ```
//!

use futures::StreamExt;
use nym_sdk::mixnet::{self, IncludedSurbs, MixnetClient, MixnetMessageSender};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// How many times Alice asks.
const ROUNDS: usize = 5;

/// The size of each of Bob's replies: about 22 packets, more than the 18 SURBs of Alice's opening
/// batches.
const REPLY_SIZE: usize = 50 * 1024;

const RECEIVE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long Bob's message to himself is given to reach his gateway before Alice writes to him.
const ANNOUNCE_PAUSE: Duration = Duration::from_secs(2);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    nym_bin_common::logging::setup_tracing_logger();

    let mut args = std::env::args().skip(1);
    let network = args.next().unwrap_or_else(|| "sandbox".to_string());
    let alice_gateway = args.next();
    let bob_gateway = args.next().or_else(|| alice_gateway.clone());

    let mut alice = connect(&network, alice_gateway).await?;
    let bob = connect(&network, bob_gateway).await?;
    let bob_address = *bob.nym_address();
    println!(
        "Connected over LP on {network}: Alice is {}, Bob is {bob_address}",
        alice.nym_address()
    );

    // Bob has only registered so far, so his gateway has no address to reach him at until he sends
    // a data packet (see the module doc); whether it then comes back to him does not matter
    bob.send_message(
        bob_address,
        "Bob is listening",
        IncludedSurbs::ExposeSelfAddress,
    )
    .await?;
    tokio::time::sleep(ANNOUNCE_PAUSE).await;

    let (stop_bob, stopped) = oneshot::channel();
    let bob = tokio::spawn(answer_until_stopped(bob, stopped));

    for round in 1..=ROUNDS {
        let started = Instant::now();
        // over LP the number of SURBs asked for is ignored: Alice's client supplies the
        // conversation itself
        alice
            .send_message(
                bob_address,
                format!("request {round}"),
                IncludedSurbs::default(),
            )
            .await?;

        match tokio::time::timeout(RECEIVE_TIMEOUT, alice.next()).await {
            Ok(Some(reply)) => println!(
                "Round {round}: '{}', {} bytes, back in {:.2?}",
                String::from_utf8_lossy(&reply.message).trim_end_matches('.'),
                reply.message.len(),
                started.elapsed()
            ),
            Ok(None) => anyhow::bail!("Alice's client shut down"),
            Err(_) => {
                eprintln!(
                    "Round {round}: no reply within {}s. Check the logs for a missing LP session or route",
                    RECEIVE_TIMEOUT.as_secs()
                );
                break;
            }
        }
    }

    let _ = stop_bob.send(());
    bob.await?;
    alice.disconnect().await;
    Ok(())
}

async fn connect(network: &str, gateway: Option<String>) -> anyhow::Result<MixnetClient> {
    let network_details = match network {
        "sandbox" => mixnet::NymNetworkDetails::new_sandbox(),
        "mainnet" => mixnet::NymNetworkDetails::new_mainnet(),
        other => anyhow::bail!("unknown network '{other}', expected 'sandbox' or 'mainnet'"),
    };

    let mut builder = mixnet::MixnetClientBuilder::new_ephemeral()
        .network_details(network_details)
        .with_lp(true);
    if let Some(gateway) = gateway {
        builder = builder.request_gateway(gateway);
    }

    Ok(builder.build()?.connect_to_mixnet().await?)
}

/// Bob answers each message that comes with a sender tag with a reply of [`REPLY_SIZE`] bytes,
/// until he is told to stop.
async fn answer_until_stopped(mut bob: MixnetClient, mut stop: oneshot::Receiver<()>) {
    loop {
        let received = tokio::select! {
            _ = &mut stop => break,
            received = bob.next() => received,
        };
        let Some(received) = received else {
            eprintln!("Bob's client shut down");
            break;
        };
        let request = String::from_utf8_lossy(&received.message).into_owned();
        let Some(sender_tag) = received.sender_tag else {
            println!("Bob: '{request}' came with no sender tag, so it cannot be answered");
            continue;
        };

        println!("Bob: '{request}' came with sender tag {sender_tag}, replying through its SURBs");

        // padded, so that it takes more packets than Alice's opening batches carry
        let mut reply = format!("reply to {request}").into_bytes();
        reply.resize(REPLY_SIZE, b'.');
        if let Err(err) = bob.send_reply(sender_tag, reply).await {
            eprintln!("Bob could not reply to '{request}': {err}");
        }
    }

    bob.disconnect().await;
}
