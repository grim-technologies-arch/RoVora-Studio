# Privacy and permissions

- RoVora Studio sends no analytics.
- Messages, and whatever the agent reads to answer them, go to the provider you chose.
- Chats, designs and undo records stay on this computer. Provider programs keep their own session files.
- Assets stay local until you approve an upload, or until you turn on automatic uploads. An upload sends the file, its name and the target account or group to Roblox. Roblox then moderates it.
- To show Roblox pictures in previews, the app asks Roblox's public thumbnail service for the asset IDs a screen uses. No account or key is sent, and the pictures are kept on this computer. **Settings > Roblox pictures in previews** turns this off.
- Your Roblox API key is stored in Windows Credential Manager. It is sent only to `apis.roblox.com`. It is never given to an agent, logged or written to the project.
- Files you attach and long text you paste are copied to `~/.rovora/attachments` and opened on this computer. Their contents go to the agent you picked when you send the message. Deleting the chat deletes the copies.
- When you change provider or model in a chat, the next message carries a short summary of it, made on this computer. You can open the summary in the chat. The full transcript is kept in `~/.rovora/attachments` so the new model can search it, and is deleted with the chat.
- Generated pictures are made by the provider you chose, from the prompt its agent writes. Codex also keeps its own copy in `.codex/generated_images`.
- An agent can open public web pages through RoVora to look at screenshots of released games. Those sites see your internet address and the address the agent asked for. No account, cookie or project file is sent, addresses on your own computer or network are refused, and so are very long ones. The provider's own web tools follow the provider's rules.
- Dictation uses Windows speech recognition, which may send audio to Microsoft.

| Action | Needs |
| --- | --- |
| Read the project | Opening the project |
| Edit project files | **Can edit files**, off by default |
| Run a command outside the sandbox | Approval each time, or for the session |
| Run a model script in Blender | Approval each time, for one chat until RoVora closes, or **Run Blender scripts automatically**, off by default. The script runs with your own rights and can reach your files |
| Upload a picture, sound or video to Roblox | Approval each time, or **Upload pictures automatically**, off by default |
| Upload or insert a 3D model and its animations | Approval each time, or **Upload and insert 3D models**, off by default |
| Write to Studio | Approval of the listed changes for that place, or **Add screens to Studio automatically**, off by default |
| Undo in Studio | Your click |

Approval for one kind of action is never used for another. The four automatic choices are separate.

**Auto accept everything** is one switch for all of it, off by default. It also allows file edits and says yes to every permission prompt of Codex and Claude, so commands and scripts run with your own rights without a question. Each accepted prompt stays in the chat. RoVora still stops when an API key or a chosen Studio place is missing, and when the same thing was edited in Studio by hand, because going on would overwrite that work.

Automatic changes go only to the place that was connected when the agent finished. RoVora still asks when you edited the same thing in Studio, and stops when a picture could not be uploaded or the place changed. Each automatic upload, insert and script is tried once.
