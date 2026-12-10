//! `victory_hot_image`: the hot modules included here are compiled as the
//! image's bodies (`victory_gpu::reloadable!`), not as the runtime's slots.

fn main() {

    println!("cargo::rustc-cfg=victory_hot_image");
}
