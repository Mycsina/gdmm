#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    Float(f32),
    UInt(u32),
    Str(String),
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub values: Vec<FieldValue>,
}

#[derive(Debug, Clone)]
pub struct Record {
    pub path: String,
    pub type_name: String,
    pub fields: Vec<Field>,
}
