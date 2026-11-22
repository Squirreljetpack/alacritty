TARGET = commandspace

ASSETS_DIR = extra
RELEASE_DIR = target/release
TERMINFO = $(ASSETS_DIR)/commandspace.info

APP_NAME = CommandSpace.app
APP_TEMPLATE = $(ASSETS_DIR)/osx/CommandSpace.app
APP_DIR = $(RELEASE_DIR)/osx
APP_BINARY = $(RELEASE_DIR)/$(TARGET)
APP_BINARY_DIR = $(APP_DIR)/$(APP_NAME)/Contents/MacOS
APP_EXTRAS_DIR = $(APP_DIR)/$(APP_NAME)/Contents/Resources
APP_COMMANDSHELL_DIR = $(APP_EXTRAS_DIR)/bin
APP_HELPERS_DIR = $(APP_DIR)/$(APP_NAME)/Contents/Helpers

SETTINGS_DIR = $(HOME)/gh/_fzs/commandspace-settings
SETTINGS_APP_NAME = Commandspace Settings.app

DMG_NAME = CommandSpace.dmg
DMG_DIR = $(RELEASE_DIR)/osx

vpath $(TARGET) $(RELEASE_DIR)
vpath $(APP_NAME) $(APP_DIR)
vpath $(DMG_NAME) $(APP_DIR)

all: help

help: ## Print this help message
	@grep -E '^[a-zA-Z._-]+:.*?## .*$$' $(MAKEFILE_LIST) | sort | awk 'BEGIN {FS = ":.*?## "}; {printf "\033[36m%-30s\033[0m %s\n", $$1, $$2}'

binary: $(TARGET)-native ## Build a release binary
binary-universal: $(TARGET)-universal ## Build a universal release binary
$(TARGET)-native:
	MACOSX_DEPLOYMENT_TARGET="10.12" cargo build --release
$(TARGET)-universal:
	MACOSX_DEPLOYMENT_TARGET="10.12" cargo build --release --target=x86_64-apple-darwin
	MACOSX_DEPLOYMENT_TARGET="10.12" cargo build --release --target=aarch64-apple-darwin
	@lipo target/{x86_64,aarch64}-apple-darwin/release/$(TARGET) -create -output $(APP_BINARY)

app: $(APP_NAME)-native ## Create a CommandSpace.app
app-universal: $(APP_NAME)-universal ## Create a universal CommandSpace.app
$(APP_NAME)-%: $(TARGET)-%
	@rm -rf $(APP_DIR)/$(APP_NAME)
	@mkdir -p $(APP_DIR)
	@cp -fRp $(APP_TEMPLATE) $(APP_DIR)
	@mkdir -p $(APP_BINARY_DIR)
	@mkdir -p $(APP_EXTRAS_DIR)
	@# @tic -xe alacritty,alacritty-direct -o $(APP_EXTRAS_DIR) $(TERMINFO)
	@cp -fp $(APP_BINARY) $(APP_BINARY_DIR)
	@mkdir -p $(APP_COMMANDSHELL_DIR)
	@commandshell_path="$$(./scripts/commandshell-path.sh)"; \
		if [ -z "$$commandshell_path" ]; then echo "error: failed to resolve the commandshell binary" >&2; exit 1; fi; \
		cp -fp "$$commandshell_path" "$(APP_COMMANDSHELL_DIR)/commandshell"
	@test -d "$(SETTINGS_DIR)" || { echo "error: settings app not found at $(SETTINGS_DIR)" >&2; exit 1; }
	@test -d "$(SETTINGS_DIR)/node_modules" || npm --prefix "$(SETTINGS_DIR)" install
	@cd "$(SETTINGS_DIR)" && cargo tauri build --bundles app
	@mkdir -p $(APP_HELPERS_DIR)
	@cp -fRp "$(SETTINGS_DIR)/src-tauri/target/release/bundle/macos/$(SETTINGS_APP_NAME)" "$(APP_HELPERS_DIR)/"
	@touch -r "$(APP_BINARY)" "$(APP_DIR)/$(APP_NAME)"
	@codesign --remove-signature "$(APP_DIR)/$(APP_NAME)"
	@codesign --force --deep --sign - --entitlements "$(ASSETS_DIR)/osx/CommandSpace.entitlements" "$(APP_DIR)/$(APP_NAME)"
	@echo "Created '$(APP_NAME)' in '$(APP_DIR)'"

dmg: $(DMG_NAME)-native ## Create a CommandSpace.dmg
dmg-universal: $(DMG_NAME)-universal ## Create a universal CommandSpace.dmg
$(DMG_NAME)-%: $(APP_NAME)-%
	@echo "Packing disk image..."
	@rm -f $(DMG_DIR)/$(DMG_NAME)
	@ln -sf /Applications $(DMG_DIR)/Applications
	@hdiutil create $(DMG_DIR)/$(DMG_NAME) \
		-volname "CommandSpace" \
		-fs HFS+ \
		-srcfolder $(APP_DIR) \
		-ov -format UDZO
	@echo "Packed '$(APP_NAME)' in '$(APP_DIR)'"

install: $(INSTALL)-native ## Mount disk image
install-universal: $(INSTALL)-native ## Mount universal disk image
$(INSTALL)-%: $(DMG_NAME)-%
	@open $(DMG_DIR)/$(DMG_NAME)

.PHONY: app binary clean dmg install $(TARGET) $(TARGET)-universal

clean: ## Remove all build artifacts
	@cargo clean
