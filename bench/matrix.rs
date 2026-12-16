fn main() {
    let n: i64 = std::hint::black_box(600);
    let size = (n * n) as usize;
    let (mut a, mut b, mut c) = (vec![0.0f64; size], vec![0.0f64; size], vec![0.0f64; size]);
    for i in 0..n * n {
        a[i as usize] = (i % 10) as f64;
        b[i as usize] = (i % 7) as f64;
    }
    for i in 0..n {
        for k in 0..n {
            let x = a[(i * n + k) as usize];
            for j in 0..n {
                c[(i * n + j) as usize] += x * b[(k * n + j) as usize];
            }
        }
    }
    let sum: f64 = c.iter().sum();
    println!("{sum:?}");
}
