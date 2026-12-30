use ort::{session::Session, value::Tensor};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Read},
    path::PathBuf,
};
use tokenizers::Tokenizer;
include!("../artifacts.rs");
type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
type Request = (String, Vec<(String, Vec<String>)>);

fn verify(root: &std::path::Path) -> Result<()> {
    for &(name, size, expected) in FILES {
        let mut file = File::open(root.join(name))?;
        let mut hash = Sha256::new();
        if file.metadata()?.len() != size
            || io::copy(&mut file, &mut hash)? != size
            || format!("{:x}", hash.finalize()) != expected
        {
            return Err(format!("Invalid Kev artifact {name}").into());
        }
    }
    Ok(())
}
fn classify(
    session: &mut Session,
    tok: &Tokenizer,
    (state, questions): Request,
) -> Result<Vec<Vec<f32>>> {
    let encode = |s: &str| -> Result<Vec<i64>> {
        let tokens = tok.encode(s.replace("<|", "<¦").replace("|>", "¦>"), false)?;
        if tokens.get_ids().iter().any(|id| *id >= 151643) {
            return Err("Reserved token".into());
        }
        Ok(tokens.get_ids().iter().map(|id| *id as i64).collect())
    };
    let mut ids = vec![151659];
    ids.extend(encode(&state)?.into_iter().take(384));
    let mut groups = vec![];
    for (q, choices) in questions {
        if !(1..=16).contains(&choices.len()) {
            return Err("Invalid options".into());
        }
        ids.push(151660);
        ids.extend(encode(&q)?);
        let mut ends = vec![];
        for option in choices {
            ids.push(151648);
            ids.extend(encode(&option)?);
            ends.push(ids.len());
            ids.push(151649);
        }
        ids.push(151661);
        groups.push(ends);
    }
    let n = ids.len();
    if n > 1024 {
        return Err("Input too long".into());
    }
    let out=session.run(ort::inputs!["input_ids"=>Tensor::from_array(([1,n],ids))?,"attention_mask"=>Tensor::from_array(([1,n],vec![1i64;n]))?])?;
    let scores = out
        .get("logits")
        .ok_or("Missing logits")?
        .try_extract_tensor::<f32>()?
        .1;
    if scores.len() != n || scores.iter().any(|s| !s.is_finite()) {
        return Err("Invalid logits".into());
    }
    Ok(groups
        .into_iter()
        .map(|indices| {
            let max = indices
                .iter()
                .map(|&i| scores[i])
                .fold(f32::NEG_INFINITY, f32::max);
            let exp: Vec<_> = indices.iter().map(|&i| (scores[i] - max).exp()).collect();
            let sum: f32 = exp.iter().sum();
            exp.iter().map(|x| x / sum).collect()
        })
        .collect())
}
fn main() -> Result<()> {
    let dir = PathBuf::from(
        std::env::args_os()
            .nth(1)
            .ok_or("Missing model directory")?,
    );
    verify(&dir)?;
    let requests: Vec<Request> = serde_json::from_reader(io::stdin().take(160000))?;
    if requests.is_empty() || requests.len() > 8 {
        return Err("Invalid batch".into());
    }
    let tok = Tokenizer::from_file(dir.join("tokenizer.json"))?;
    let mut session = Session::builder(&ort::init().build()?)?
        .with_intra_threads(6)
        .map_err(|e| e.to_string())?
        .commit_from_file(dir.join("model_q4.onnx"))?;
    let answers = requests
        .into_iter()
        .map(|r| classify(&mut session, &tok, r))
        .collect::<Result<Vec<_>>>()?;
    println!("{}", serde_json::to_string(&answers)?);
    Ok(())
}
