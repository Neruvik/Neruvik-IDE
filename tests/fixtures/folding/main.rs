use std::fmt;

struct P {
    x: i32,
    y: i32,
}

impl P {
    fn sum(&self) -> i32 {
        let t = self.x + self.y;
        if t > 0 {
            t
        } else {
            0
        }
    }
}

fn main() {
    let v = vec![
        1,
        2,
    ];
    println!("{:?}", v);
}
