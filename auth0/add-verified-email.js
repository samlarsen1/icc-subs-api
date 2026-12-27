/**
 * Auth0 Action, trigger "Login / Post Login". Paste this into the Auth0 dashboard: see README.md
 * in this folder. It adds the user's verified email address and name to access tokens for the
 * Subs API, which Auth0 leaves out by default.
 *
 * An unverified address is never added, because the API links accounts and recognises the first
 * admins by email.
 */
exports.onExecutePostLogin = async (event, api) => {
  if (!event.resource_server) return; // not a token for one of our APIs
  if (event.user.email && event.user.email_verified === true) {
    api.accessToken.setCustomClaim('https://icc-subs/verified_email', event.user.email);
  }
  if (event.user.name) {
    api.accessToken.setCustomClaim('https://icc-subs/name', event.user.name);
  }
};
