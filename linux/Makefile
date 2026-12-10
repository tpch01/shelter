PREFIX ?= /usr/local
AGENT_SKILLS_DIR ?= $(HOME)/.codex/skills

.PHONY: build browser install install-agent
build:
	cargo build --release --locked

browser:
	install -d target/browser/firefox target/browser/chromium
	install -m644 browser/firefox/manifest.json browser/shelter-browser.js target/browser/firefox/
	install -m644 browser/chromium/manifest.json browser/shelter-browser.js target/browser/chromium/

install: build browser
	install -d "$(DESTDIR)$(PREFIX)/bin" "$(DESTDIR)$(PREFIX)/share/applications"
	install -d "$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps"
	install -d "$(DESTDIR)$(PREFIX)/share/shelter/browser/firefox" "$(DESTDIR)$(PREFIX)/share/shelter/browser/chromium"
	install -m755 target/release/shelter target/release/shelter-cli target/release/shelter-browser "$(DESTDIR)$(PREFIX)/bin/"
	install -m644 data/io.github.tpch01.Shelter.desktop "$(DESTDIR)$(PREFIX)/share/applications/"
	install -m644 data/icons/io.github.tpch01.Shelter.png "$(DESTDIR)$(PREFIX)/share/icons/hicolor/256x256/apps/"
	install -m644 target/browser/firefox/manifest.json target/browser/firefox/shelter-browser.js "$(DESTDIR)$(PREFIX)/share/shelter/browser/firefox/"
	install -m644 target/browser/chromium/manifest.json target/browser/chromium/shelter-browser.js "$(DESTDIR)$(PREFIX)/share/shelter/browser/chromium/"

install-agent:
	install -d "$(DESTDIR)$(AGENT_SKILLS_DIR)/shelter-downloads"
	install -m644 agent/shelter-downloads/SKILL.md "$(DESTDIR)$(AGENT_SKILLS_DIR)/shelter-downloads/SKILL.md"
