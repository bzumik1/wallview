"""Constants for the WallView integration."""

from typing import Final

DOMAIN: Final = "wallview"
ESPHOME_DOMAIN: Final = "esphome"

EVENT_SIGN_IN_REQUESTED: Final = "esphome.wallview_sign_in_requested"
EVENT_PANEL_INCIDENT: Final = "esphome.wallview_incident"
EVENT_UPDATE_RESULT: Final = "esphome.wallview_update_result"
EVENT_VOICE_FILLERS_WANTED: Final = "esphome.wallview_voice_fillers_wanted"
EVENT_LANGUAGE_REQUESTED: Final = "esphome.wallview_language_requested"
EVENT_INCIDENT: Final = "wallview_incident"

ACTION_PAIR: Final = "pair"
ACTION_DIAGNOSTICS: Final = "diagnostics"
ACTION_REPLAY_INCIDENTS: Final = "replay_incidents"
ACTION_VOICE_FILLERS_USE: Final = "voice_fillers_use"
ACTION_VOICE_FILLERS_PUT: Final = "voice_fillers_put"
ACTION_VOICE_FILLERS_COMMIT: Final = "voice_fillers_commit"
ACTION_LANGUAGE: Final = "home_assistant_language"

SERVICE_REGENERATE_VOICE_FILLERS: Final = "regenerate_voice_fillers"

FAULT_RESTARTS_UNIQUE_ID_SUFFIXES: Final = (
    "/0/sensor/Fault restarts",
    "-sensor-fault_restarts",
)

INCIDENT_FIELDS: Final = (
    "device_id",
    "incident_id",
    "kind",
    "severity",
    "detail",
    "occurred_utc",
    "occurred_uptime",
    "first_utc",
    "first_uptime",
    "boot_seq",
    "count",
)

KIND_OVERHEATING: Final = "overheating"
KIND_KERNEL_CRASH: Final = "kernel_crash"

CONF_USER_ID: Final = "user_id"
CONF_REFRESH_TOKEN_ID: Final = "refresh_token_id"
CONF_GENERATE_FILLERS: Final = "generate_fillers"

USER_NAME: Final = "WallView"
PAIRING_LIFETIME_SECONDS: Final = 600
PAIR_URL: Final = "/api/wallview/pair"

ISSUE_ESPHOME_MISSING: Final = "esphome_missing"
ISSUE_FAULT_RESTARTS: Final = "fault_restarts"
ISSUE_UPDATE: Final = "update"

CONF_SHOW_DASHBOARD: Final = "show_dashboard"
CONF_PREVIOUS_URL: Final = "previous_url"
KIOSK_PATH: Final = "/wallview"
