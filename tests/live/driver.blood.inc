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
    if action == "@narrow" || action == "@wide" || action == "@normal" {
        let width = if action=="@wide" {1920u32}else if action=="@narrow" {1000u32}else{1160u32}
        let height = if action=="@narrow" {660u32}else{720u32}
        // Win32 clamps set_logical_size to the monitor's available space.
        if action=="@wide" {
            let _=win.set_min_size(width.to_f32(),height.to_f32())
        }else{
            let _=win.set_min_size(990.0,620.0)
            win.set_logical_size(width,height)
        }
        // Programmatic Win32 sizing may not queue a new viewport event.
        scene.input_with(mut s,.Resize {width:width.to_f32(),height:height.to_f32()},draw,on)
    } else if action == "@top" {
        // A worker feed initially follows the latest message. Bring the
        // completion heading into view before capturing or tabbing to it.
        follow=false
        scroll_feed(mut scene,mut s,0.0-1000000.0)
    } else if action == "@scroll" || action == "@restored" || action == "@activate" {
        let feed = feed_id(s.rows[3])
        if action == "@scroll" {
            let .Some(rect) = scene.rect_of(feed) else {return 16}
            if rect.x<=380.0 {return 17}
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
            let key = s.rows[j+2].clone()
            let controls = if key.starts_with("verify-") || key.starts_with("*verify-") || key.starts_with("expand:check-") {"controls${key}"}else{"controls${j}"}
            let button_id = feed.child(controls).child("b0")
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
