//! Talks to `counter-service`. It uses the async API, so replies and pushed messages are futures
//! and streams.

#![deny(clippy::all)]
#![warn(clippy::pedantic)]

use std::{env, error::Error, ffi::CStr, process::ExitCode};

use counter::{BY, ERROR, NAME, OP, SERVICE, VALUE};
use futures::StreamExt;
use xpc::{
    connection::stream::PeerConnection, error::ErrorKind, message::Dictionary, rc::Retained,
};

const USAGE: &str = "usage: counter incr <name> [by] | counter get <name> | counter watch";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut connection = PeerConnection::connect(SERVICE);
    match args.as_slice() {
        ["incr", name] => incr(&connection, name, 1).await,
        ["incr", name, by] => incr(&connection, name, by.parse()?).await,
        ["get", name] => {
            let request = Dictionary::builder()
                .insert(OP, c"get")
                .try_insert(NAME, *name)?
                .build();
            println!("{name} = {}", value(&connection, request).await?);
            Ok(())
        }
        ["watch"] => watch(&mut connection).await,
        _ => Err(USAGE.into()),
    }
}

async fn incr(connection: &PeerConnection, name: &str, by: i64) -> Result<(), Box<dyn Error>> {
    let request = Dictionary::builder()
        .insert(OP, c"incr")
        .try_insert(NAME, name)?
        .insert(BY, by)
        .build();
    println!("{name} = {}", value(connection, request).await?);
    Ok(())
}

/// Sends a request and returns the reply's value, or the service's error.
async fn value(
    connection: &PeerConnection,
    request: Retained<Dictionary>,
) -> Result<i64, Box<dyn Error>> {
    let reply = connection.send_message_with_reply(request).await?;
    if let Some(error) = reply.try_get_as::<&str>(ERROR)? {
        return Err(error.into());
    }
    Ok(reply.get_as(VALUE).ok_or("the reply has no value")?)
}

async fn watch(connection: &mut PeerConnection) -> Result<(), Box<dyn Error>> {
    let request = Dictionary::builder().insert(OP, c"watch").build();
    loop {
        // After an interruption, the next message starts the service again
        connection.send_message_with_reply(&request).await?;
        println!("watching {}", SERVICE.to_string_lossy());
        loop {
            match connection.next().await {
                Some(Ok(update)) => {
                    if let (Some(name), Some(value)) =
                        (update.get_as::<&CStr>(NAME), update.get_as::<i64>(VALUE))
                    {
                        println!("{} = {value}", name.to_string_lossy());
                    }
                }
                Some(Err(e)) if e.kind() == ErrorKind::ConnectionInterrupted => {
                    println!("the service went away, watching again");
                    break;
                }
                Some(Err(e)) => return Err(e.into()),
                None => return Ok(()),
            }
        }
    }
}
