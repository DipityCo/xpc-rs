BIN   := $(CURDIR)/target/debug/counter-service
PLIST := $(HOME)/Library/LaunchAgents/com.example.counter.plist

.PHONY: install uninstall

install:
	cargo build
	mkdir -p $(dir $(PLIST))
	sed 's|@BIN@|$(BIN)|' com.example.counter.plist.in > $(PLIST)
	launchctl bootstrap gui/$$(id -u) $(PLIST)

uninstall:
	launchctl bootout gui/$$(id -u) $(PLIST)
	rm $(PLIST)
