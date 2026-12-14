import {PayPalCommerceProvider} from "../../../../packages/integrations/dist/paypal-commerce.js";
const now="2026-02-01T00:00:00.000Z";
Date.now=()=>Date.parse(now);
const amount={currency_code:"USD",value:"12.30"};
const paths={
  "/v2/payments/captures/C":{id:"C",status:"COMPLETED",amount,update_time:now,supplementary_data:{related_ids:{order_id:"O"}}},
  "/v2/checkout/orders/O":{id:"O",purchase_units:[{payee:{merchant_id:"M"},amount,custom_id:"token",payments:{captures:[{id:"C"}]}}]},
  "/v2/payments/refunds/R":{id:"R",amount:{...amount,value:"6.15"},status:"COMPLETED",links:[{rel:"up",href:"https://api-m.sandbox.paypal.com/v2/payments/captures/C"}]},
  "/v1/customer/disputes/D":{dispute_id:"D",status:"OPEN",disputed_transactions:[{seller_transaction_id:"C"}]},
  "/v1/billing/subscriptions/I-1":{id:"I-1",plan_id:"P",custom_id:"token",create_time:"2025-01-01T00:00:00Z"},
  "/v1/billing/plans/P":{id:"P",billing_cycles:[{tenure_type:"REGULAR",frequency:{interval_unit:"MONTH",interval_count:1},total_cycles:0,pricing_scheme:{fixed_price:amount}}]},
};
const cases=[];
for(const [kind,resource] of [
  ["PAYMENT.CAPTURE.COMPLETED",{id:"C"}],["PAYMENT.CAPTURE.REVERSED",{id:"C"}],
  ["PAYMENT.CAPTURE.REFUNDED",{id:"R"}],["CUSTOMER.DISPUTE.CREATED",{dispute_id:"D"}],
  ["BILLING.SUBSCRIPTION.ACTIVATED",{id:"I-1"}],["PAYMENT.SALE.COMPLETED",{billing_agreement_id:"I-1"}],
]){
  const steps=[];
  const provider=new PayPalCommerceProvider({
    credentials:async()=>({merchantId:"M",clientId:"app",clientSecret:"fixture"}),
    fetch:async url=>{
      const {pathname,search}=new URL(url);
      if(pathname==="/v1/oauth2/token")return Response.json({access_token:"fixture",expires_in:60,token_type:"Bearer"});
      const row=pathname.endsWith("/transactions")?{transactions:steps.length===2?[
        {id:"S",status:"COMPLETED",time:"2025-02-01T00:00:00Z",amount_with_breakdown:{gross_amount:amount}}]:[]}:paths[pathname];
      if(!row)throw Error("unexpected path");
      steps.push(["GET "+pathname+search+" ",200,row]);
      return Response.json(row);
    }
  });
  const expected=await provider.reconcile({deploymentId:"cell",ownerId:"creator",environment:"sandbox"},"app",
    {eventId:"EV",eventType:kind,payload:JSON.stringify({id:"EV",resource})});
  cases.push({kind,resource,steps,expected,now});
}
console.log(JSON.stringify(cases));
