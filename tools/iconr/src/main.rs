use resvg::{tiny_skia,usvg};
fn main(){let a:Vec<String>=std::env::args().collect();let t=usvg::Tree::from_str(&std::fs::read_to_string(&a[1]).unwrap(),&Default::default()).unwrap();
for w in a[3..].iter(){let n:u32=w.parse().unwrap();let k=n as f32/t.size().width();let mut p=tiny_skia::Pixmap::new(n,n).unwrap();resvg::render(&t,tiny_skia::Transform::from_scale(k,k),&mut p.as_mut());p.save_png(format!("{}/{}.png",a[2],n)).unwrap();}}
