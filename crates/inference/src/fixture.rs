//! Deterministic pure-Rust ONNX protobuf fixture builder for smoke testing.
//!
//! Generates a minimal, specification-compliant ONNX `ModelProto` (`ir_version = 9`,
//! `opset = 17`) implementing `Y = X + X` (`Add(X, X)`) over `float32` tensors with
//! a symbolic dynamic 1D shape `[N]`.
//!
//! Using a pure-Rust encoder guarantees 100% reproducible fixture generation with
//! zero Python or external ML framework dependencies.

/// Returns the deterministic binary ONNX payload for `Y = X + X` (`float32[N]`).
#[must_use]
pub fn build_add_self_f32_onnx_bytes() -> Vec<u8> {
    // NodeProto: op_type="Add", name="add_self", input=["X", "X"], output=["Y"]
    let mut node = Vec::new();
    encode_string_field(&mut node, 1, "X");
    encode_string_field(&mut node, 1, "X");
    encode_string_field(&mut node, 2, "Y");
    encode_string_field(&mut node, 3, "add_self");
    encode_string_field(&mut node, 4, "Add");

    // ValueInfoProto for input "X" and output "Y" (FLOAT = 1, shape = [dim_param: "N"])
    let input_x = encode_tensor_value_info("X", 1, "N");
    let output_y = encode_tensor_value_info("Y", 1, "N");

    // GraphProto
    let mut graph = Vec::new();
    encode_bytes_field(&mut graph, 1, &node);
    encode_string_field(&mut graph, 2, "add_self_graph");
    encode_bytes_field(&mut graph, 11, &input_x);
    encode_bytes_field(&mut graph, 12, &output_y);

    // OperatorSetIdProto: domain="" (default ONNX), version=17
    let mut opset = Vec::new();
    encode_varint_field(&mut opset, 2, 17);

    // ModelProto
    let mut model = Vec::new();
    encode_varint_field(&mut model, 1, 9); // ir_version = 9
    encode_string_field(&mut model, 2, "ruhmanga-fixture-gen"); // producer_name
    encode_string_field(&mut model, 3, "0.1.0"); // producer_version
    encode_varint_field(&mut model, 5, 1); // model_version
    encode_string_field(
        &mut model,
        6,
        "Deterministic smoke-test ONNX model: Y = X + X (float32, dynamic shape [N])",
    );
    encode_bytes_field(&mut model, 7, &graph); // graph
    encode_bytes_field(&mut model, 8, &opset); // opset_import

    model
}

fn encode_tensor_value_info(name: &str, elem_type: u64, dim_param: &str) -> Vec<u8> {
    // TensorShapeProto.Dimension { dim_param = dim_param }
    let mut dim = Vec::new();
    encode_string_field(&mut dim, 2, dim_param);

    // TensorShapeProto { dim = [dim] }
    let mut shape = Vec::new();
    encode_bytes_field(&mut shape, 1, &dim);

    // TypeProto.Tensor { elem_type = elem_type, shape = shape }
    let mut tensor_type = Vec::new();
    encode_varint_field(&mut tensor_type, 1, elem_type);
    encode_bytes_field(&mut tensor_type, 2, &shape);

    // TypeProto { tensor_type = tensor_type }
    let mut type_proto = Vec::new();
    encode_bytes_field(&mut type_proto, 1, &tensor_type);

    // ValueInfoProto { name = name, type = type_proto }
    let mut value_info = Vec::new();
    encode_string_field(&mut value_info, 1, name);
    encode_bytes_field(&mut value_info, 2, &type_proto);
    value_info
}

fn encode_varint_field(buf: &mut Vec<u8>, field_number: u32, value: u64) {
    encode_varint(buf, u64::from(field_number) << 3);
    encode_varint(buf, value);
}

fn encode_string_field(buf: &mut Vec<u8>, field_number: u32, value: &str) {
    encode_bytes_field(buf, field_number, value.as_bytes());
}

fn encode_bytes_field(buf: &mut Vec<u8>, field_number: u32, value: &[u8]) {
    encode_varint(buf, (u64::from(field_number) << 3) | 2);
    encode_varint(buf, value.len() as u64);
    buf.extend_from_slice(value);
}

fn encode_varint(buf: &mut Vec<u8>, mut value: u64) {
    loop {
        let mut byte = (value & 0x7F) as u8;
        value >>= 7;
        if value != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if value == 0 {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_builder_is_deterministic_and_non_empty() {
        let a = build_add_self_f32_onnx_bytes();
        let b = build_add_self_f32_onnx_bytes();
        assert_eq!(a, b);
        assert!(a.len() > 100);
        assert!(a.len() < 1024);
    }
}
