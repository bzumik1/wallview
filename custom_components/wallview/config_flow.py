"""Config flow for the WallView integration."""

from typing import Any

import probatio

from homeassistant.config_entries import (
    ConfigEntry,
    ConfigFlow,
    ConfigFlowResult,
    OptionsFlow,
)
from homeassistant.core import callback
from homeassistant.helpers.device_registry import format_mac
from homeassistant.helpers.service_info.zeroconf import ZeroconfServiceInfo

from .const import CONF_GENERATE_FILLERS, CONF_SHOW_DASHBOARD, DOMAIN
from .dashboard import (
    DashboardUrlError,
    async_apply_dashboard_option,
    form_placeholders,
    shows_dashboard,
)
from .voice_fillers import filler_consent


class WallViewConfigFlow(ConfigFlow, domain=DOMAIN):
    """Approve kiosk sign-in for a discovered WallView panel."""

    VERSION = 2

    def __init__(self) -> None:
        """Initialize the flow."""
        self._name = ""

    async def async_step_zeroconf(
        self, discovery_info: ZeroconfServiceInfo
    ) -> ConfigFlowResult:
        """Handle a panel discovered through its ESPHome mDNS record."""
        mac = discovery_info.properties.get("mac")
        if not mac:
            return self.async_abort(reason="not_wallview")
        self._name = (
            discovery_info.properties.get("friendly_name")
            or discovery_info.name.split(".", 1)[0]
        )
        await self.async_set_unique_id(format_mac(mac))
        self._abort_if_unique_id_configured()
        self.context["title_placeholders"] = {"name": self._name}
        return await self.async_step_confirm()

    async def async_step_confirm(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Ask for kiosk approval and separate consent to synthesize filler words."""
        if user_input is not None:
            return self.async_create_entry(
                title=self._name,
                data={
                    CONF_GENERATE_FILLERS: user_input.get(CONF_GENERATE_FILLERS, False)
                },
            )
        return self.async_show_form(
            step_id="confirm",
            description_placeholders={"name": self._name},
            data_schema=probatio.Schema(
                {probatio.Required(CONF_GENERATE_FILLERS, default=False): bool}
            ),
        )

    async def async_step_user(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Explain that panels are only added through discovery."""
        return self.async_abort(reason="discovery_only")

    @staticmethod
    @callback
    def async_get_options_flow(config_entry: ConfigEntry) -> OptionsFlow:
        """Return the options flow of a panel."""
        return WallViewOptionsFlow()


class WallViewOptionsFlow(OptionsFlow):
    """Configure the dashboard and filler word generation."""

    async def async_step_init(
        self, user_input: dict[str, Any] | None = None
    ) -> ConfigFlowResult:
        """Offer the current dashboard and voice settings."""
        errors: dict[str, str] = {}
        show = shows_dashboard(self.hass, self.config_entry)
        consent = filler_consent(self.config_entry)
        generate = consent is True
        if user_input is not None:
            consent_only = (
                user_input[CONF_SHOW_DASHBOARD] == show
                and user_input[CONF_GENERATE_FILLERS] != generate
            )
            show = user_input[CONF_SHOW_DASHBOARD]
            generate = user_input[CONF_GENERATE_FILLERS]
            try:
                if consent_only:
                    options = dict(self.config_entry.options)
                else:
                    options = await async_apply_dashboard_option(
                        self.hass, self.config_entry, show
                    )
            except DashboardUrlError as err:
                errors["base"] = err.reason
            else:
                if generate or consent is not None:
                    options[CONF_GENERATE_FILLERS] = generate
                return self.async_create_entry(data=options)
        schema = probatio.Schema(
            {
                probatio.Required(CONF_SHOW_DASHBOARD, default=show): bool,
                probatio.Required(CONF_GENERATE_FILLERS, default=generate): bool,
            }
        )
        return self.async_show_form(
            step_id="init",
            data_schema=schema,
            errors=errors,
            description_placeholders=form_placeholders(self.hass, self.config_entry),
        )
