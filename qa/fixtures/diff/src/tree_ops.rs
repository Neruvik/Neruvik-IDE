use std::path::{Path, PathBuf};

pub struct TreeMenu {
    pub open: bool,
}

pub struct Node {
    pub name: String,
    pub path: PathBuf,
}

impl TreeMenu {
    pub fn show(&mut self, ui: &mut Ui, node: &Node) -> Option<TreeAction> {
        // setup 13
        // setup 14
        // setup 15
        // setup 16
        let mut action = None;
        ui.label(&node.name);
        action
    }
}

// helper 24
// helper 25
// helper 26
// helper 27
// helper 28
// helper 29
// helper 30
// helper 31
// helper 32
// helper 33
// helper 34
// helper 35
// helper 36
// helper 37
// helper 38
// helper 39
// helper 40
fn confirm_delete(&mut self, path: &Path) -> bool {
    self.dialog = Some(Dialog::confirm("Delete?"));
    false
}

// helper 46
// helper 47
// helper 48
// helper 49
// helper 50
// helper 51
// helper 52
// helper 53
// helper 54
// helper 55
// helper 56
// helper 57
// helper 58
// helper 59
// helper 60
// helper 61
// helper 62
// helper 63
// helper 64
// helper 65
// helper 66
// helper 67
// helper 68
// helper 69
// helper 70
// helper 71
// helper 72
// helper 73
// helper 74
// helper 75
// helper 76
// helper 77
// helper 78
// helper 79
// helper 80
// helper 81
// helper 82
// helper 83
// helper 84
// helper 85
// helper 86
fn move_to_trash(&mut self, path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|e| e.to_string())
}

// helper 91
// helper 92
// helper 93
// helper 94
// helper 95
// helper 96
// helper 97
// helper 98
// helper 99
// helper 100
// helper 101
// helper 102
// helper 103
// helper 104
// helper 105
// helper 106
// helper 107
// helper 108
// helper 109
// helper 110
// helper 111
// helper 112
// helper 113
// helper 114
// helper 115
// helper 116
// helper 117
// helper 118
fn rename(&mut self, path: &Path, name: &str) {
    let new = parent.join(old);
    std::fs::rename(path, &new)
}
