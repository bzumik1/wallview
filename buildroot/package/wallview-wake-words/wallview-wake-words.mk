WALLVIEW_WAKE_WORDS_VERSION = okay_nabu_20241226.3
WALLVIEW_WAKE_WORDS_SITE = https://github.com/kahrendt/microWakeWord/releases/download/$(WALLVIEW_WAKE_WORDS_VERSION)
WALLVIEW_WAKE_WORDS_SOURCE = okay_nabu.json
WALLVIEW_WAKE_WORDS_LICENSE_COMMIT = 4665173cd35f1cff9a61e06fc427f124766c488e
WALLVIEW_WAKE_WORDS_EXTRA_DOWNLOADS = \
	okay_nabu.tflite \
	https://raw.githubusercontent.com/kahrendt/microWakeWord/$(WALLVIEW_WAKE_WORDS_LICENSE_COMMIT)/LICENSE
WALLVIEW_WAKE_WORDS_LICENSE = Apache-2.0
WALLVIEW_WAKE_WORDS_LICENSE_FILES = LICENSE
WALLVIEW_WAKE_WORDS_FILES = okay_nabu.json okay_nabu.tflite LICENSE

define WALLVIEW_WAKE_WORDS_EXTRACT_CMDS
	$(foreach file,$(WALLVIEW_WAKE_WORDS_FILES),cp $(WALLVIEW_WAKE_WORDS_DL_DIR)/$(file) $(@D)/$(file)$(sep))
endef

define WALLVIEW_WAKE_WORDS_INSTALL_TARGET_CMDS
	$(foreach file,$(WALLVIEW_WAKE_WORDS_FILES),$(INSTALL) -D -m 0644 $(@D)/$(file) $(TARGET_DIR)/usr/share/wallview/wake-words/$(file)$(sep))
endef

$(eval $(generic-package))
