mod instruction;
mod vm;

use vm::VM;

fn main() {
    println!("Hello, world!");

    let mut vm = VM::init(65536);
    vm.run();
}
