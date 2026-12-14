import { PayPalCommerceProvider } from "../../../../packages/integrations/dist/paypal-commerce.js";
const scenarios=[];
for (const [status,currency,value,variant] of [
  ["COMPLETED","USD","12.30"],["PENDING","JPY","1230.00"],["DECLINED","CAD","12.300"],
  ["FAILED","TWD","1230"],["REFUNDED","HUF","1230"],["PARTIALLY_REFUNDED","EUR","12.3"],
  ["COMPLETED","USD","12.30","quantity"],["COMPLETED","USD","12.30","tax"],
  ["COMPLETED","USD","12.30","split"],["COMPLETED","USD","12.30","partial"],
]) {
  const amount={currency_code:currency,value};
  const captures=(variant==="split"?["C-1","C-2"]:["C-1"]).map(id=>({
    id,status,amount:variant==="partial"?{...amount,value:"11.00"}:amount,
    supplementary_data:{related_ids:{order_id:"O-1"}},create_time:"2026-01-01T00:00:00Z",
  }));
  const order={id:"O-1",status:"COMPLETED",purchase_units:[{
    payee:{merchant_id:"M-1"},custom_id:"ref",items:[{quantity:variant==="quantity"?"2":"1",sku:"book"}],
    amount:variant==="tax"?{...amount,breakdown:{tax_total:{value:"0.23"}}}:amount,
    payments:{captures:captures.map(({id})=>({id}))},
  }],payment_source:{paypal:{email_address:"member@example.test"}}};
  const provider=new PayPalCommerceProvider({
    credentials:async()=>({merchantId:"M-1",clientId:"app",clientSecret:"fixture"}),
    fetch:async url=>{
      const path=new URL(url).pathname;
      if(path==="/v1/oauth2/token")return Response.json({access_token:"fixture",expires_in:60,token_type:"Bearer"});
      if(path==="/v2/checkout/orders/O-1")return Response.json(order);
      const row=captures.find(c=>path==="/v2/payments/captures/"+c.id);
      if(!row)throw Error("unexpected path");
      return Response.json(row);
    }
  });
  const expected=await provider.reconcile({deploymentId:"cell",ownerId:"creator",environment:"sandbox"},"connection",{orderId:"O-1"});
  scenarios.push({order,captures,currency,expected});
}
console.log(JSON.stringify(scenarios));
