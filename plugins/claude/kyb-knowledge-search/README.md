# KYB Knowledge Search

Find a runbook or engineering decision in the KYB instance your team already runs. Search by a few words or open a saved entry by key. Results include entry keys so you can find the underlying records again.

This Claude Code plugin provides a search skill for a KYB MCP connection you set up yourself. It contains instructions only. The skill runs on explicit invocation and uses the read tools on the KYB server you choose.

## Set up KYB

Follow the [KYB installation guide](https://kybmemory.com/#install) and connect your instance to Claude Code. For a local instance, run:

```sh
claude mcp add --transport http --scope local kyb 'http://127.0.0.1:9310/mcp?readonly=1'
```

If you already connected your instance, use that connection. For a remote or authenticated instance, follow the [KYB MCP setup guide](https://github.com/alex09x/kyb#mcp) and use your server's read-only endpoint.

## Search

```text
/kyb-knowledge-search:search release checklist
```

The skill passes your search terms or key to your configured KYB connection. See the [privacy policy](./PRIVACY.md) for details and the [KYB issue tracker](https://github.com/alex09x/kyb/issues) for support.
