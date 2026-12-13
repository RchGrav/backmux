use super::{evaluation,providers::{self,Result,Endpoint},gateway::{self,Route}};
use crate::acp::probe_io::CancelPipe;
use serde_json::json;
use std::sync::{Arc,Mutex};
pub fn cli(args:&[String])->Result<i32>{
 if args[0]==gateway::harness::RELAY{return gateway::harness::relay(&args[1..])}
 let store=providers::store()?;
 let flag=|k:&str|args.windows(2).find(|a|a[0]==k).map(|a|a[1].clone());
 let provider=flag("--provider").unwrap_or_else(||"venice".into());
 let output=match args[0].as_str(){
 "provider"=>match args.get(1).map(String::as_str){
 Some("add")=>{let id=args.get(2).ok_or("Provide an ID.")?.clone();
 let endpoint=Endpoint{id:id.clone(),name:flag("--name").unwrap_or(id),base:flag("--base-url").ok_or("Provide --base-url.")?,credential:flag("--secret"),responses:args.contains(&"--responses".into()),messages:args.contains(&"--messages".into())};
 endpoint.configure(&store)?;json!(endpoint)}
 _=>json!(Endpoint::list(&store))},
 "models"=>{let (mut models,warning)=Endpoint::get(&store,&provider)?.catalog(&store,args.contains(&"--refresh".into()))?;
 if args.contains(&"--tools".into()){models.retain(|m|m.tools==Some(true))}
 if flag("--sort").as_deref()==Some("price"){models.sort_by(|a,b|a.input_usd_per_million.unwrap_or(f64::MAX).total_cmp(&b.input_usd_per_million.unwrap_or(f64::MAX)))}
 json!({"models":models,"warning":warning})}
 "acp"=>{
 let offline=args.contains(&"--offline".into());
 if offline==args.contains(&"--live".into()){return Err("Select --offline or --live.".into())}
 let route=Route{provider,model:flag("--model").unwrap_or_else(||"bmux".into()),credential:flag("--secret"),offline,budget:flag("--budget").map(|x|x.parse()).transpose().map_err(|_|"Invalid budget.")?};
 route.validate()?;
 let budget=route.budget.map(|v|Arc::new(Mutex::new(v)));
 let cancel=CancelPipe::new().map_err(|e|e.to_string())?;
 let entries=evaluation::entries()?;
 let mut count=0;
 for e in entries.iter().filter(|e|args.contains(&"--all".into())||args[2..].contains(&e.agent.id)){
 eprintln!("Testing {}",e.agent.id);
 let result=evaluation::test(&store,e,route.clone(),budget.clone(),cancel.clone());
 println!("{result}");count+=1;
 }
 if count==0{return Err("Choose a registry ID or --all.".into())}
 return Ok(0)
 }
 _=>{match args.get(1).map(String::as_str){
 Some("bmux.credentials.list")=>json!(providers::credentials(&store)?),
 Some("bmux.compatibility.list")=>json!(providers::records(&store,"compatibility.jsonl")),
 Some("bmux.usage.list")=>json!(providers::records(&store,"usage.jsonl")),
 Some("bmux.agents.list")=>json!(super::agents(&evaluation::entries()?,"")),
 _=>return Err("Use bmux.agents.list, bmux.credentials.list, bmux.usage.list or bmux.compatibility.list.".into())}}
 };
 println!("{}",serde_json::to_string_pretty(&output).unwrap());Ok(0)
}
