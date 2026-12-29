# Clipy: let Claude watch your screen recordings

Some things are easier to show than to type. Record your screen with
[Clipy](https://clipy.online) and talk it through, then give Claude the link.
Claude reads what was said, sees what was shown, and gets to work.

This plugin works in Claude chat, Cowork and Claude Code. It has two parts: the
Clipy connector, and a skill that shows Claude how to use a recording well.

## Try it

Paste a Clipy link and ask:

```text
Watch this recording and tell me what it shows: https://clipy.online/video/<id>
Turn this recording into a bug report with steps to reproduce.
Write a how-to guide from my latest Clipy recording.
Find the recording where we talked about pricing.
```

Claude answers with the timestamps that back it up.

## What Claude can do with it

- Read a recording: the transcript, the summary, and the key moments with a
  screenshot of each.
- Search everything you recorded by what was said, and jump to the moment.
- Read the console errors and network requests captured with a bug recording.
- When you ask: rename, tag and file recordings, change who can open a share
  link, add a comment, cut a section by its transcript, or turn a recording into
  a Jira or Linear issue or a Confluence page.

It cannot delete, make or upload a recording.

## Set it up

1. Install the plugin.
2. On the plugin's page, connect **Clipy** under Connectors. In Claude Code, run
   `/mcp` and pick Clipy. You sign in to Clipy in your browser.

Sign in with the Clipy account that holds your recordings. No account yet? Clipy
is free to start: 7-day free trial, no card needed.

There is nothing to install on your computer, and no API key to paste.

## Privacy

- The plugin connects to one server, Clipy's own: `https://clipy.online/api/mcp`.
  Screenshots load from Clipy's file host, `cdn.clipy.online`. It runs no program
  or script on your computer.
- **Claude sends to Clipy:** your search words, the recording it wants to read,
  and, for a change you asked for, the new text: a title, description, tag,
  folder name, comment or note.
- **Clipy sends back:** the recording's transcript, summary and screenshots; what
  was clicked and where the pointer went; any browser logs captured with it,
  which can include the text of a form if full network detail was on; and, when
  you ask about them, videos you imported, folders, comments and viewing
  figures, with the names of the people who commented or watched. All of this
  becomes part of your Claude conversation.
- When you connect, Clipy shows what Claude is asking to do, and nothing is
  shared until you allow it.
- When someone reads a public recording this way, its owner can see that it was
  read.
- A recording goes to Jira, Linear, Confluence or another tool only if you
  connected that tool in Clipy and ask Claude to send it there.
- You can disconnect at any time in Clipy, under Settings, Connected apps.

## More

- How the connector works: [clipy.online/docs/mcp](https://clipy.online/docs/mcp)
- Help: [clipy.online/support](https://clipy.online/support)
- [Privacy policy](https://clipy.online/privacy) and [terms](https://clipy.online/terms)

License: Apache-2.0.
