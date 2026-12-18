use aws_sdk_s3::Client as S3Client;
use aws_sdk_s3::config::Credentials;
use aws_sdk_s3::types::{CorsConfiguration, CorsRule};
use aws_types::region::Region;
use std::env;
use std::path::PathBuf;
use tokio::fs::create_dir_all;

#[derive(Clone)]
pub enum ObjectStore {
    S3 {
        s3_client: S3Client,
        bucket_name: String,
    },
    Local {
        storage_directory: PathBuf,
    },
}

impl ObjectStore {
    pub async fn new() -> ObjectStore {
        let region = env::var("AWS_DEFAULT_REGION").expect("AWS_DEFAULT_REGION is a required environment variable, see the README for further information");

        if region == "localstore" {
            let storage_directory = env::current_dir()
                .expect("Failed to get current working directory")
                .join("object_storage");
            create_dir_all(&storage_directory)
                .await
                .expect("Failed to create object storage directory");

            return ObjectStore::Local { storage_directory };
        }

        let endpoint_url =
            env::var("AWS_ENDPOINT_URL").expect("AWS_ENDPOINT_URL is missing, see README");
        let bucket_name =
            env::var("AWS_S3_BUCKET_NAME").expect("AWS_S3_BUCKET_NAME is missing, see README");
        let access_key_id =
            env::var("AWS_ACCESS_KEY_ID").expect("AWS_ACCESS_KEY_ID is missing, see README");
        let secret_access_key = env::var("AWS_SECRET_ACCESS_KEY")
            .expect("AWS_SECRET_ACCESS_KEY is missing, see README");

        let credentials = Credentials::new(access_key_id, secret_access_key, None, None, "custom");

        let cors_rule = CorsRule::builder()
            .allowed_origins("*")
            .allowed_methods("GET")
            .allowed_methods("PUT")
            .allowed_headers("*")
            .expose_headers("ETag")
            .expose_headers("Content-Length")
            .max_age_seconds(3600)
            .build()
            .expect("failed to build cors rule");

        let cors_config = CorsConfiguration::builder()
            .cors_rules(cors_rule)
            .build()
            .expect("failed to build cors configuration");

        let config = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .endpoint_url(endpoint_url)
            .region(Region::new(region))
            .credentials_provider(credentials)
            .load()
            .await;
        let s3_client = S3Client::new(&config);

        s3_client
            .put_bucket_cors()
            .bucket(&bucket_name)
            .cors_configuration(cors_config)
            .send()
            .await
            .expect("failed to set the cors configuration, does the API key have permission to run PutBucketCors?");

        ObjectStore::S3 {
            s3_client,
            bucket_name,
        }
    }
}
