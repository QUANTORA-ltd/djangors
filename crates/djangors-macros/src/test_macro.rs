use proc_macro2::TokenStream;
use quote::quote;
use syn::parse::{Parse, ParseStream};
use syn::{FnArg, Ident, ItemFn, Path, Token};

struct TestArgs {
    schema: Option<Path>,
}

impl Parse for TestArgs {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        if input.is_empty() {
            return Ok(Self { schema: None });
        }
        let key: Ident = input.parse()?;
        if key != "schema" {
            return Err(syn::Error::new_spanned(
                key,
                "unsupported #[djangors_test::test] argument; expected `schema = <fn_path>`",
            ));
        }
        let _: Token![=] = input.parse()?;
        let schema: Path = input.parse()?;
        if !input.is_empty() {
            let _: Token![,] = input.parse()?;
            if !input.is_empty() {
                return Err(syn::Error::new(
                    input.span(),
                    "unexpected trailing tokens in #[djangors_test::test]",
                ));
            }
        }
        Ok(Self {
            schema: Some(schema),
        })
    }
}

pub fn expand_test(attr: TokenStream, item: TokenStream) -> syn::Result<TokenStream> {
    let args = syn::parse2::<TestArgs>(attr)?;
    let func = syn::parse2::<ItemFn>(item)?;

    if func.sig.asyncness.is_none() {
        return Err(syn::Error::new_spanned(
            &func.sig,
            "#[djangors_test::test] requires an `async fn`",
        ));
    }

    if func.sig.inputs.is_empty() {
        if let Some(schema) = args.schema {
            return Err(syn::Error::new_spanned(
                schema,
                "`schema = ...` requires a `db: djangors_test::TestTransaction` parameter",
            ));
        }
        return Ok(quote! {
            #[::tokio::test]
            #func
        });
    }

    if func.sig.inputs.len() > 1 {
        return Err(syn::Error::new_spanned(
            &func.sig.inputs,
            "#[djangors_test::test] accepts at most one parameter (`db: djangors_test::TestTransaction`)",
        ));
    }

    let param = match func.sig.inputs.first().expect("checked len == 1") {
        FnArg::Typed(pat_ty) => pat_ty,
        FnArg::Receiver(r) => {
            return Err(syn::Error::new_spanned(
                r,
                "#[djangors_test::test] cannot be applied to methods taking `self`",
            ))
        }
    };

    let pat = &param.pat;
    let ty = &param.ty;
    let attrs = &func.attrs;
    let vis = &func.vis;
    let fn_name = &func.sig.ident;
    let ret = &func.sig.output;
    let block = &func.block;

    if let Some(schema_fn) = args.schema {
        Ok(quote! {
            #(#attrs)*
            #[::tokio::test]
            #vis async fn #fn_name() #ret {
                let __shared = ::djangors_test::shared_test_db_for_schema(
                    ::djangors_test::schema_key(&#schema_fn),
                    ::djangors_test::schema_tag(&#schema_fn),
                    |__db| ::std::boxed::Box::pin(async move { #schema_fn(__db).await }),
                )
                .await
                .expect("djangors_test::test schema setup failed");
                let __tx = __shared
                    .begin_test()
                    .await
                    .expect("djangors_test::test failed to begin test transaction");
                let __rollback = __tx.rollback_handle();
                let __res = ::tokio::spawn(async move {
                    let #pat: #ty = __tx;
                    #block
                })
                .await;
                let _ = __rollback.rollback().await;
                match __res {
                    ::std::result::Result::Ok(val) => val,
                    ::std::result::Result::Err(err) if err.is_panic() => {
                        ::std::panic::resume_unwind(err.into_panic())
                    }
                    ::std::result::Result::Err(err) => {
                        panic!("djangors_test::test task failed: {err}")
                    }
                }
            }
        })
    } else {
        Ok(quote! {
            #(#attrs)*
            #[::tokio::test]
            #vis async fn #fn_name() #ret {
                let __test_db = ::djangors_test::TestDatabase::isolated()
                    .await
                    .expect("djangors_test::test failed to provision isolated database");
                let __tx = __test_db
                    .begin_tx()
                    .await
                    .expect("djangors_test::test failed to begin test transaction");
                let __rollback = __tx.rollback_handle();
                let __res = ::tokio::spawn(async move {
                    let #pat: #ty = __tx;
                    #block
                })
                .await;
                let _ = __rollback.rollback().await;
                let _ = __test_db.cleanup().await;
                match __res {
                    ::std::result::Result::Ok(val) => val,
                    ::std::result::Result::Err(err) if err.is_panic() => {
                        ::std::panic::resume_unwind(err.into_panic())
                    }
                    ::std::result::Result::Err(err) => {
                        panic!("djangors_test::test task failed: {err}")
                    }
                }
            }
        })
    }
}
