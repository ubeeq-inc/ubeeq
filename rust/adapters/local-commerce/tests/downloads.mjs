import { commerceDownloadFilename } from "../../../../packages/commerce-runtime/dist/download-filename.js";
import { CommerceService } from "../../../../packages/commerce/dist/index.js";
import { renderWebsiteGalleryGroup } from "../../../../packages/ui/dist/website-gallery.js";
import { SqliteCommerceStore } from "../../../../adapters/local/dist/index.js";
import { createHash } from "node:crypto";
const store = new SqliteCommerceStore("tenant", process.argv[2], "x".repeat(32));
const service = new CommerceService({
  store, tokenKey:"x".repeat(32), publicBaseUrl:"https://shop.example.test/",
  now:()=>new Date("2024-01-31T12:34:56.789Z"),
  assets:{read:async()=>Buffer.from("abc")},
});
const {id:customerId} = await service.customerProfile("member");
const scope={deploymentId:"tenant",ownerId:"writer",environment:"sandbox"};
const title="Gallery <A> & 'quotes'",label='A "plate" & art';
await store.transaction(tx=>{
  tx.insert("offer",{...scope,id:"version",offerId:"book",title,files:["photo"]});
  tx.insert("purchase",{...scope,id:"sale",customerId,offerVersionId:"version",state:"active"});
  tx.insert("gift",{...scope,id:"gift",customerId,offerVersionId:"version",state:"claimed"});
  for(const id of ["photo","zip"]){
    tx.insert("asset",{...scope,id,label,state:"available",contentType:id==="photo"?"image/jpeg":"application/zip",
      byteLength:3,checksum:createHash("sha256").update("abc").digest("hex"),objectId:"private"});
  }
  tx.insert("package",{...scope,id:"archive",offerVersionId:"version",assetId:"zip",state:"ready"});
  for(const [id,type] of [["gallery","gallery"],["file","download"],["bundle","package"],["gift","gallery"]]){
    tx.insert("entitlement",{...scope,id,customerId,state:"active",startsAt:"2024-01-01T00:00:00.000Z",
      ...(id==="gift"?{giftId:"gift"}:{purchaseId:"sale"}),benefit:{type},assetIds:[type==="package"?"zip":"photo"]});
  }
});
const link=await service.authorizeDownload("member","photo");
const signed=new URL(link.url).searchParams.get("token");
await service.download("photo",signed);
const html = id=>renderWebsiteGalleryGroup([{id,title,href:"/commerce/purchases",
  photos:[{src:link.url+"&rendition=display",thumbnail:link.url+"&rendition=thumbnail",originalAssetId:"photo",
    ...(id==="sale"?{downloadAssetId:"photo"}:{}),title:label,alt:label}],
  downloads:id==="sale"?[{label:"Download ZIP",assetId:"zip"}]:[],
}]);
const names=[[".🌟 book.JPEG.","image/jpeg"],["archive.mp4","application/zip"],[".","text/plain"],["z".repeat(180),"image/png"],["file.txt","audio/ogg; charset=utf-8"]]
  .map(([label,type])=>[label,type,commerceDownloadFilename(label,type)]);
console.log(JSON.stringify({link,signed,names,sale:html("sale"),gift:html("gift")}));
store.close();
