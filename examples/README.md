# Examples

`counter` keeps named counters in a launchd service. Its client increments and reads them, and can watch for changes, which the service pushes to every watching client.

- `src/bin/counter-service.rs` is the service, written with the callback API in `xpc::connection`.
- `src/main.rs` is the client, written with the async API in `xpc::connection::stream`.
- `src/lib.rs` defines the messages they exchange.

To run it:

1. `make -C examples/counter install` builds both binaries and registers `com.example.counter` with launchd as a per-user agent.
2. In one terminal, run `examples/counter/target/debug/counter watch`.
3. In another, run `counter incr apples`, `counter incr apples 5` and `counter get apples` from the same directory. The watcher prints each change. `counter get plums` gets an error reply.
4. `launchctl kickstart -k gui/$(id -u)/com.example.counter` restarts the service. The watcher sees the interruption and registers again.
5. `make -C examples/counter uninstall` removes the agent.

launchd starts the service on the first message. The service exits after 30 seconds with no messages and no clients, and its counts start over when launchd starts it again. `ProcessType` is `Adaptive`, so launchd raises the service's priority while it handles messages and lowers it while it waits. Its output goes to `/tmp/com.example.counter.log`.
