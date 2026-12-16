fn main() {
    let size: i64 = std::hint::black_box(1200);
    let mut inside = 0i64;
    for py in 0..size {
        for px in 0..size {
            let cx = px as f64 / size as f64 * 3.0 - 2.0;
            let cy = py as f64 / size as f64 * 2.0 - 1.0;
            let (mut x, mut y, mut step) = (0.0f64, 0.0f64, 0i64);
            while step < 200 && x * x + y * y <= 4.0 {
                let next = x * x - y * y + cx;
                y = 2.0 * x * y + cy;
                x = next;
                step += 1;
            }
            if step == 200 {
                inside += 1;
            }
        }
    }
    println!("{inside}");
}
