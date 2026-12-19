(module
    ;; Пример WASM-плагина SheoUB.
    ;; Собрать в wasm: wat2wasm hello.wat -o hello.wasm  (или скомпилировать Rust в wasm32-unknown-unknown)
    ;; Использование: .plug hello [аргументы]
    (import "env" "log" (func $log (param i32 i32)))
    (import "env" "send_message" (func $send (param i32 i32) (result i32)))
    (memory (export "memory") 1)
    (data (i32.const 1024) "Привет из WASM-плагина SheoUB!")
    (func (export "sheo_alloc") (param i32) (result i32)
        (i32.const 2048))
    (func (export "handle") (param i32 i32) (result i32)
        (call $log (i32.const 1024) (i32.const 6))
        (drop (call $send (i32.const 1024) (i32.const 64)))
        (i32.const 0))
)
