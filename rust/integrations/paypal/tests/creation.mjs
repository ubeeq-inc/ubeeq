import {PayPalCommerceProvider} from "../../../../packages/integrations/dist/paypal-commerce.js";
const cases=[];
for(const [billing,known,currency] of [[null,false,"USD"],["month",true,"JPY"],["year",false,"USD"]]){
 const order={id:"checkout",reference:"token",environment:"sandbox",currency,amountMinor:1230,billing};
 const offer={billing,title:"Gallery membership"};
 const app={merchantId:known?"seller":undefined,webhookId:"WH"};
 const steps=[];
 const links=[{rel:billing?"approve":"payer-action",href:"https://www.sandbox.paypal.com/approve"}];
 let unit,plan;
 const fetch=async(url,init)=>{
   const path=new URL(url).pathname;
   if(path==="/v1/oauth2/token")return Response.json({access_token:"fixture",token_type:"Bearer",expires_in:90});
   const input=init.body?JSON.parse(init.body):null;
   let reply;
   switch(path){
     case "/v1/notifications/webhooks/WH": reply={id:"WH",url:"https://shop.example.test/hook",event_types:input[0].value};break;
     case "/v2/checkout/orders": unit=input.purchase_units[0];reply={id:"O",links};break;
     case "/v2/checkout/orders/O": reply={id:"O",purchase_units:[{...unit,payee:{merchant_id:"seller"}}]};break;
     case "/v1/catalogs/products":reply={id:"PROD"};break;
     case "/v1/billing/plans":plan=input;reply={id:"P"};break;
     case "/v1/billing/plans/P":reply={id:"P",...plan};break;
     case "/v1/billing/subscriptions":reply={id:"I-1",links};break;
     case "/v1/billing/subscriptions/I-1":reply={id:"I-1",plan_id:"P",custom_id:order.reference};break;
     default:throw Error(path);
   }
   const headers=new Headers(init.headers);
   steps.push([init.method+" "+path+" ",200,{input,request:headers.get("paypal-request-id"),prefer:headers.get("prefer"),reply}]);
   return Response.json(reply);
 };
 const provider=new PayPalCommerceProvider({publicBaseUrl:"https://shop.example.test/",fetch,credentials:async()=>({...app,clientId:"app",clientSecret:"fixture"})});
 const expected=await provider.createOrder(order,offer);
 cases.push({order,app,offer,steps,expected});
}
console.log(JSON.stringify(cases));
