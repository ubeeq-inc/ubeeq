// Preload a one-use test public key. The real verifier still validates every claim and signature.
import {createRequire} from 'node:module';

export function preloadKeys(jwks) {
  const {CognitoJwtVerifier}=createRequire(import.meta.url)('aws-jwt-verify');
  const create=CognitoJwtVerifier.create.bind(CognitoJwtVerifier);
  CognitoJwtVerifier.create=(...args)=>{
    const verifier=create(...args);
    verifier.cacheJwks(jwks);
    return verifier;
  };
}
