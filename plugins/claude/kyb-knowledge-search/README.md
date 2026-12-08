# KYB Knowledge Search

Find a runbook or engineering decision in the KYB instance your team already runs. Search by a few words or open a saved entry by key. Results include entry keys so you can find the underlying records again.

The plugin is designed for Claude Code with a configured `kyb` command on the machine. It was tested with KYB 0.3.4. Set up the CLI and your KYB instance with the [KYB installation guide](https://kybmemory.com/#install).

Invoke the search explicitly in Claude Code:

```text
/kyb-knowledge-search:search release checklist
```

The plugin uses `kyb query` and `kyb get` to read existing entries. The CLI sends the search terms or key you supply to your configured KYB instance. See [Data handling and privacy](./PRIVACY.md) and [file an issue](https://github.com/alex09x/kyb/issues) for support.
