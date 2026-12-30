// Scripted QA windows must never dispatch stray desktop clicks to the host.
if s.testing { s.action = "" }
if count > 0 && s.testing {
    let i = 8u64
    let action = ""
    while i < s.rows.len() {
        if s.rows[i] == "drive" {
            action = s.rows[i+1].clone()
            if s.rows[i+2] != "" {
                let _ = win.screenshot("${s.rows[i+2]}.png")
            }
        }
        if s.rows[i] == "edit" {
            let j = 8u64
            while j < s.rows.len() {
                if field(s.rows[j+1]) && s.rows[j+2] == s.rows[i+2] {
                    let value = s.rows[i+3].clone()
                    ui.dispatch_with(mut scene,mut s,.Edit(j+3,move value),draw,on)
                    break
                }
                j += 4
            }
        }
        i += 4
    }
    if action == "@back" {
        scene.input_with(mut s,.Key {key:.Left,mods:ui.Mods {opt:true}},draw,on)
    } else if action == "@forward" {
        scene.input_with(mut s,.Key {key:.Right,mods:ui.Mods {opt:true}},draw,on)
    } else if action == "panel:commands" {
        scene.input_with(mut s,.Key {key:.Tab,mods:ui.Mods {}},draw,on)
        if scene.focused().is_none() {return 10}
        scene.input_with(mut s,.Key { key:.Char {ch:'k'},mods:ui.Mods {ctrl:true} },draw,on)
    } else if action == "@alternate" {
        if previous.is_none() || scene.focused().bits!=previous.bits {return 11}
        scene.input_with(mut s,.Key { key:.Char {ch:'p'},mods:ui.Mods {ctrl:true,shift:true} },draw,on)
    } else if action == "@changes" {
        scene.input_with(mut s,.Key {key:.Char {ch:'c'},mods:ui.Mods {}},draw,on)
        scene.input_with(mut s,.Key {key:.Char {ch:'h'},mods:ui.Mods {}},draw,on)
        scene.input_with(mut s,.Key {key:.Enter,mods:ui.Mods {}},draw,on)
    } else if action == "@escape" {
        scene.input_with(mut s,.Key { key:.Escape,mods:ui.Mods {} },draw,on)
    } else if action != "" { ui.dispatch_with(mut scene,mut s,.Click(move action),draw,on) }
}
