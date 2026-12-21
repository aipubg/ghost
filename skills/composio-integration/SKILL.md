---
name: composio-integration
description: Connect to and use third-party services via Composio toolkit integrations
allowed-tools: ["Read", "Bash"]
---

Integrate a third-party service using Composio:

1. **Identify the toolkit** — which Composio toolkit covers the target service (GitHub, Slack, Gmail, Notion, etc.)
2. **Check connection** — confirm the service is connected and credentials are valid
3. **List available actions** for the toolkit
4. **Execute the requested action** with correct parameters
5. **Handle errors** — expired tokens, rate limits, missing permissions
6. **Report results** — what action was taken, what the service returned

For new connections: guide the user through the OAuth flow; never store credentials in files.
