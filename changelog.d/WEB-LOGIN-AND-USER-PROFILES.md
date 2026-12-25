- The plan page shows who is signed in, offers to change the user through the login proxy and keeps a
  profile per login: shown name, colours and, for a reader, the order of the projects
  (`sign_out_url` and `[readers]` in `owner-web.toml`). The publisher writes data files of each reader
  (`PLANGRAPH_WEB_READERS`); serving a reader only those files needs the web container's configuration.
  Every write names the login it was made for and is refused for another one; the sidecar of the login proxy
  passes that header, so it is updated together with the service.
- The tab drops the former login's data on refusal. Learned question wording is shown only for the
  login that learned it, after the service names that login.
- An open tab clears and fetches its data again when the same login's access changes.
