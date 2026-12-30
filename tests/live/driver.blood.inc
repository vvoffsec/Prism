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
    if action != "" { ui.dispatch_with(mut scene,mut s,.Click(move action),draw,on) }
}
