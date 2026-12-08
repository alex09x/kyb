# KYB Knowledge Search privacy policy

This plugin connects to the KYB instance you configure using the read-only MCP endpoint. When you invoke the search skill, the local MCP adapter sends the terms or entry key you provide to that instance and receives matching entries in the current session. Avoid including personal data or secrets in search terms.

If you supply an access token, Claude Code keeps it in its secure credential store and passes it to the local MCP adapter. The adapter uses it only to authenticate to the configured instance. The plugin has no developer-hosted service, telemetry, or data storage. Your KYB operator manages the service and the retention of any server logs. Anthropic handles the Claude session under its own privacy policy.

For questions about this plugin, contact its maintainers through the [KYB repository](https://github.com/alex09x/kyb).
