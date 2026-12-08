# KYB Knowledge Search

Find a runbook or engineering decision in the KYB instance your team already runs. Search by a few words or open a saved entry by key. Results include entry keys so you can find the underlying records again.

Configure the plugin in Claude Code with the base URL of a [self-hosted KYB instance](https://kybmemory.com/#install). Enter the URL without a trailing slash or the `/mcp` path. Provide a read-only token in the masked configuration field if the instance enforces authentication. Use HTTPS for a remote instance.

Invoke the search in Claude Code:

```text
/kyb-knowledge-search:search release checklist
```

The plugin connects to the read-only MCP endpoint on the configured KYB instance and sends the search terms or entry key you supply. Claude Code runs the bundled Bash adapter as the plugin’s MCP server. The adapter requires Bash, curl, and jq. See the [privacy policy](./PRIVACY.md) for data handling and the [KYB repository](https://github.com/alex09x/kyb/issues) for support.
