use std::env;
use std::process::exit;

fn main() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        print_usage();
        exit(1);
    }

    let command = &args[1];
    match command.as_str() {
        "new" => {
            if args.len() < 3 {
                eprintln!("Error: Missing project name.");
                print_usage();
                exit(1);
            }
            let project_name = &args[2];
            println!("🚀 Initializing new Ferrumite project: {}", project_name);
            println!("✅ Scaffolding complete!");
        }
        "build" => {
            println!("🔨 Building Ferrumite application...");
            println!("✅ Build complete!");
        }
        "dev" => {
            println!("⚙️ Starting Ferrumite development server...");
            println!("✅ Server running.");
        }
        "--help" | "-h" => {
            print_usage();
        }
        "--version" | "-v" => {
            println!("Ferrumite CLI v0.1.0");
        }
        _ => {
            eprintln!("Error: Unknown command '{}'", command);
            print_usage();
            exit(1);
        }
    }
}

fn print_usage() {
    println!("Ferrumite CLI - Build blazing fast desktop apps");
    println!("Usage:");
    println!("  ferrumite <command> [args]");
    println!("\nCommands:");
    println!("  new <name>    Create a new Ferrumite project");
    println!("  build         Compile the current project for production");
    println!("  dev           Run the current project in development mode");
    println!("\nOptions:");
    println!("  -h, --help    Show help information");
    println!("  -v, --version Show version information");
}
