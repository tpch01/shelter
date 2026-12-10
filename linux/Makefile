PREFIX ?= /usr/local
AGENT_SKILLS_DIR ?= $(HOME)/.codex/skills

.PHONY: build install install-agent
build:
	cargo build --release --locked

install: build
	install -Dm755 target/release/shelter "$(DESTDIR)$(PREFIX)/bin/shelter"
	install -Dm755 target/release/shelter-cli "$(DESTDIR)$(PREFIX)/bin/shelter-cli"
	install -Dm644 data/io.github.tpch01.Shelter.desktop "$(DESTDIR)$(PREFIX)/share/applications/io.github.tpch01.Shelter.desktop"
	install -Dm644 data/icons/io.github.tpch01.Shelter.png "$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/io.github.tpch01.Shelter.png"

install-agent:
	install -d "$(DESTDIR)$(AGENT_SKILLS_DIR)/shelter-downloads"
	install -m644 agent/shelter-downloads/SKILL.md "$(DESTDIR)$(AGENT_SKILLS_DIR)/shelter-downloads/SKILL.md"
