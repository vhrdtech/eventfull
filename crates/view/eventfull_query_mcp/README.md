# eventfull_query_mcp

The questions of `eventfull_query` as MCP tools, for agents:

- `questions`: the questions with their arguments, and the projects that can be asked.
- `describe`: one project in short, with its tracks.
- `ask`: one question's answer.

`Face::serve` speaks the protocol over any byte stream: stdin and stdout, or a socket of a program that has a project
open. A `Projects` says what can be asked: `Allowed` opens files under the paths it was given and no others.

A reply has a size limit and says how to go on. What was read from a file stands between two marks of the reply, as data.
