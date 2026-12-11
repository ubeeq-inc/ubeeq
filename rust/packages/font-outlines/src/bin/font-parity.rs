//! Execute actual byte-font parsing, layout and path output for host fixtures.
use serde_json::{Value, json};
use std::io::{self, Read};
use ubeeq_font_outlines::{
    decimal,
    font::{Font, Limits, Options},
    text,
};
fn main() {
    let mut input = String::new();
    io::stdin().read_to_string(&mut input).unwrap();
    let cases: Vec<Value> = serde_json::from_str(&input).unwrap();
    let mut output = Vec::new();
    for c in cases {
        if c["kind"] == "decimal" {
            output.push(json!({"id":c["id"],"value":{"coordinate":decimal::coordinate(c["value"].as_f64().unwrap(),c["digits"].as_u64().unwrap()as u8),"fixed":decimal::fixed(c["value"].as_f64().unwrap(),c["digits"].as_u64().unwrap()as u8)}}));
            continue;
        }
        let bytes = std::fs::read(c["font"].as_str().unwrap()).unwrap();
        let options: Options = serde_json::from_value(c["options"].clone()).unwrap();
        let result = (|| -> Result<Value, String> {
            let font = Font::new(&bytes, options, Limits::default())?;
            let value = c["text"].as_str().unwrap();
            let size = c["size"].as_f64().unwrap();
            let path = font.path(
                value,
                c["x"].as_f64().unwrap(),
                c["y"].as_f64().unwrap(),
                size,
            )?;
            let svg = path
                .iter()
                .map(|p| p.svg())
                .collect::<Result<Vec<_>, _>>()?
                .join("");
            let fit = if let Some(options) = c.get("fit") {
                Some(text::fit(
                    value,
                    &font,
                    &serde_json::from_value(options.clone()).unwrap(),
                )?)
            } else {
                None
            };
            Ok(
                json!({"glyphs":font.glyphs(value)?.iter().map(|g|g.0).collect::<Vec<_>>(),"advance":font.advance_width(value,size)?,"measurement":text::measure(value,&font,size,c["spacing"].as_f64().unwrap_or(0.))?,"svg":svg,"commands":path,"fit":fit}),
            )
        })();
        output.push(match result {
            Ok(value) => json!({"id":c["id"],"ok":true,"value":value}),
            Err(error) => json!({"id":c["id"],"ok":false,"error":error}),
        });
    }
    println!("{}", serde_json::to_string(&output).unwrap());
}
