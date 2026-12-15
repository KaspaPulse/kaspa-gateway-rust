;; Source for the Wry custom protocol example. Build locally with wat2wasm wasm.wat -o wasm.wasm.
(module
  (table 0 0 funcref)
  (memory (export "memory") 1)
  (func (export "main") (result i32) i32.const 42))
