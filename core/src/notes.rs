//! Short notes on apps whose ways are not visible in their windows.

pub fn for_app(bundle: &str) -> Option<&'static str> {
    Some(match bundle {
        "com.apple.finder" => "Finder: rename with click on the row, key enter, key cmd+a, type \"new name\", key enter. New folder: key cmd+shift+n. Duplicate: click the row, then key cmd+d. Double opens an item.",
        "com.apple.calculator" => "Calculator: press the keys by name, one after the other: click \"1\", click \"Multiply\", click \"Equals\". Start with click \"All Clear\" or \"Clear\" if the display is not 0. Report the result with say after a look.",
        "com.apple.Safari" | "com.google.Chrome" | "org.mozilla.firefox" | "company.thebrowser.Browser" => "Browser: open a web address with open \"https://...\". The address field also searches the web.",
        "com.apple.TextEdit" => "TextEdit: the document is one text-area. New first line: type e5 first \"text\\n\" with the reference of the text-area. New last line: type e5 \"\\ntext\". Edit > Transformations and the Format menu only change selected text: for the whole text click the text-area and key cmd+a before the menu step. Save with key cmd+s.",
        "com.apple.systempreferences" => "System Settings: pick a pane in the list on the left, then look. General contains About, Software Update, Storage and Sharing.",
        _ => return None,
    })
}

pub fn is_browser(bundle: &str) -> bool {
    ["com.apple.Safari", "com.google.Chrome", "org.mozilla.firefox", "company.thebrowser", "com.microsoft.edgemac", "com.brave.Browser", "com.operasoftware", "com.vivaldi"].iter().any(|b| bundle.starts_with(b))
}
