// Scripted QA windows must never dispatch stray desktop clicks to the host.
if s.testing { s.action = "" }
if count > 0 && s.testing {
    let i = 8u64
    let action = ""
    let target = ""
    while i < s.rows.len() {
        if s.rows[i] == "drive" {
            action = s.rows[i+1].clone()
            target = s.rows[i+3].clone()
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
    if action == "@narrow" {
        win.set_logical_size(1000u32,660u32)
        // Programmatic Win32 sizing may not queue a new viewport event.
        scene.input_with(mut s,.Resize {width:1000.0,height:660.0},draw,on)
    } else if action == "@scroll" || action == "@restored" || action == "@activate" {
        let feed = ui.key("root").child("page").child("panes").child("document").child("feed${s.rows[3]}")
        if action == "@scroll" {
            scene.input_with(mut s,.Key { key:.Tab,mods:ui.Mods {} },draw,on)
            scene.input_with(mut s,.Key { key:.PageDown,mods:ui.Mods {} },draw,on)
        } else if action == "@restored" {
            if review_scroll<100.0 || scene.scroll_of(feed)!=review_scroll || scene.focused().bits!=review_focus.bits {return 13}
            scene.input_with(mut s,.Key { key:.PageUp,mods:ui.Mods {} },draw,on)
        } else {
            if target=="combine-open" && scene.scroll_of(feed)>0.0 {return 12}
            // Find a single feed button by row. Only Tab may move focus.
            let j = 8u64
            while j < s.rows.len() {
                if s.rows[j]=="feed" && s.rows[j+1]=="buttons" && (s.rows[j+2]==target || s.rows[j+2]=="*${target}") {break}
                j += 4
            }
            if j>=s.rows.len() {
                let _=Wire.send("@button-missing")
                return 14
            }
            let button_id = feed.child("controls${j}").child("b0")
            let turns = 0u64
            while scene.focused().bits!=button_id.bits {
                if turns>256 {
                    let _=Wire.send("@tab-unreachable")
                    return 15
                }
                scene.input_with(mut s,.Key {key:.Tab,mods:ui.Mods {}},draw,on)
                turns += 1
            }
            scene.input_with(mut s,.Key {key:.Enter,mods:ui.Mods {}},draw,on)
        }
    } else if action == "@back" {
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
