//! 诊断工具：直接运行 battery_status_blocking，打印岛体实际会显示的电量列表
//! 用法：cargo run --release --example btdump

fn main() {
    let v = island_lib::battery::battery_status_blocking();
    println!("battery entries: {}", v.len());
    for b in v {
        println!(
            "  [{}] {} {}% charging={}",
            if b.is_internal { "内置" } else { "蓝牙" },
            b.name,
            b.percentage,
            b.charging
        );
    }
}
