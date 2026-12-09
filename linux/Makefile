PREFIX ?= /usr/local

.PHONY: build install
build:
	cargo build --release --locked

install: build
	install -Dm755 target/release/shelter "$(DESTDIR)$(PREFIX)/bin/shelter"
	install -Dm644 data/io.github.tpch01.Shelter.desktop "$(DESTDIR)$(PREFIX)/share/applications/io.github.tpch01.Shelter.desktop"
	install -Dm644 data/icons/io.github.tpch01.Shelter.png "$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/io.github.tpch01.Shelter.png"
