- The plan page shows who is signed in, offers to change the user through the login proxy and keeps a
  profile per login: shown name, colours and, for a reader, the order of the projects
  (`sign_out_url` and `[readers]` in `owner-web.toml`). The publisher writes data files of each reader
  (`PLANGRAPH_WEB_READERS`); serving a reader only those files needs the web container's configuration.
  The owner’s existing saves work before the owner enables login-header forwarding in the running
  sidecar. The page uses the state response to enable profiles and test saves as soon as the header
  arrives. Writes with a present header require one readable login matching the authenticated user.
- The tab drops the former login's data on refusal. Learned question wording is shown only for the
  login that learned it, after the service names that login.
- An open tab clears and fetches its data again when the same login's access changes.
