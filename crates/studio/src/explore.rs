//! Read-only browsing of the pinned place, one level at a time.

use rovora_design::luau;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Gateway, SHORT};

/// One step down the tree. The name guards against the order having changed.
pub type Step = (String, usize);

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Child {
    #[serde(rename = "n")]
    pub name: String,
    #[serde(rename = "c")]
    pub class: String,
    #[serde(rename = "k")]
    pub children: usize,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Details {
    #[serde(default)]
    pub props: Vec<(String, String)>,
    pub source: Option<String>,
}

const WALK: &str = "local steps = game:GetService('HttpService'):JSONDecode(PATH)\nlocal at: any = game\n\
    for _, s in steps do local c = at:GetChildren()[s[2] + 1]; if not c or c.Name ~= s[1] then error('RV_MOVED: ' .. s[1] .. ' is no longer there. Refresh the explorer.', 0) end; at = c end\n";
/// Services people actually edit. The rest of the engine's services are noise here.
const TOP: &str = "Workspace,Players,Lighting,ReplicatedFirst,ReplicatedStorage,ServerScriptService,ServerStorage,StarterGui,StarterPack,StarterPlayer,SoundService,Teams,TextChatService";

impl Gateway {
    fn walk(&self, path: &[Step], rest: &str) -> Result<Value, String> {
        let target = self.verified()?;
        let steps = json!(path).to_string();
        // A JSON string literal is a valid Luau string for everything JSON can hold except \u and \/.
        let literal = luau::quote(&steps);
        self.luau(&target.studio_id, "Edit", &format!("local PATH = {literal}\n{}\n{WALK}{rest}", luau::REPLY), SHORT)
    }

    pub fn children(&self, path: &[Step]) -> Result<Vec<(usize, Child)>, String> {
        let filter = if path.is_empty() { format!("local top = {{}}; for n in ('{TOP}'):gmatch('%a+') do top[n] = true end\n") } else { "local top = nil\n".into() };
        let reply = self.walk(
            path,
            &format!(
                "{filter}local out = {{}}\nfor i, c in at:GetChildren() do\n if (not top or top[c.ClassName]) and #out < 2000 then table.insert(out, {{ i - 1, {{ n = c.Name, c = c.ClassName, k = #c:GetChildren() }} }}) end\nend\n\
                 return reply({{ rows = out }})"
            ),
        )?;
        if reply["rows"].as_array().is_none_or(Vec::is_empty) {
            return Ok(vec![]);
        }
        serde_json::from_value(reply["rows"].clone()).map_err(|e| e.to_string())
    }

    pub fn details(&self, path: &[Step]) -> Result<Details, String> {
        let reply = self.walk(
            path,
            "local props = {}\n\
             for _, p in {'ClassName','Archivable','Enabled','Visible','Position','Size','AnchorPoint','Transparency','BackgroundColor3','Text','TextSize','Font','Color','Material','Anchored','CanCollide','Value','RunContext'} do\n\
             \x20local ok, v = pcall(function() return (at :: any)[p] end)\n if ok and typeof(v) ~= 'Instance' then table.insert(props, { p, string.sub(tostring(v), 1, 200) }) end\nend\n\
             for k, v in at:GetAttributes() do table.insert(props, { '@' .. k, string.sub(tostring(v), 1, 200) }) end\n\
             local source = nil\nif at:IsA('LuaSourceContainer') then source = string.sub((at :: any).Source, 1, 1000000) end\n\
             return reply({ props = props, source = source })",
        )?;
        serde_json::from_value(reply).map_err(|e| e.to_string())
    }
}
