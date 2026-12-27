# Auth0 Action: add the verified email

Auth0's access tokens do not say who the user is beyond an id. The API needs a verified email
address to create an account, to link a person's different sign-ins, and to recognise the first
admins. This Action adds it. Without it, `GET /api/me` answers 403 "Your email address is not
verified".

## Set it up

1. Sign in at <https://manage.auth0.com> and pick the tenant that Subs uses.
2. Open **Actions > Library**, then choose **Create Action > Build from scratch**.
3. Name it `Add verified email`, choose the trigger **Login / Post Login** and keep the
   suggested runtime. Choose **Create**.
4. Replace all the code in the editor with the contents of `add-verified-email.js`.
5. Choose **Deploy**. A deployed Action still does nothing until the next step.
6. Open **Actions > Triggers** and choose **post-login**. Drag `Add verified email` between
   **Start** and **Complete**, then choose **Apply**.
7. Sign out of Subs and back in. Tokens issued earlier do not have the email address.

It needs no secrets or dependencies. If you change the file here, paste and deploy it again.
