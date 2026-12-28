# caravan: `caravan lib install` takes --perl and `--`, after which every argument is a target.
# Each dist's .meta/<dist> gets cpanm's two files, read-only, as ExtUtils::Install leaves
# them, and a reinstall replaces them. A project's cpanfile is read with the perl a plenv
# shim on PATH names, not through the shim. --reinstall builds the target again but not
# what it needs (cpm #309). A path target's install record names its absolute file: URL.
# From what tests/caravan/t/cpm_args.t checked through `caravan cpm install`.
use strict;
use Test::More;
use Config;
use Cwd ();
use Path::Tiny ();
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

delete @ENV{qw(CARAVAN_PERL PLENV_VERSION PLENV_DIR)};

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, $prereq) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    Path::Tiny::path("$dir/lib/$path.pm")->parent->mkpath;
    Path::Tiny::path("$dir/lib/$path.pm")->spew("package $module;\nour \$VERSION = '$version';\n1;\n");
    my $prereq_pm = $prereq ? "PREREQ_PM => { '$prereq' => 0 }," : "";
    Path::Tiny::path("$dir/Makefile.PL")->spew("use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version', $prereq_pm);\n");
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $one = dist("Caravan-CpmArgsOne", "0.01");
my $two = dist("Caravan-CpmArgsTwo", "0.02");
my $three = dist("Caravan-CpmArgsThree", "0.03", "Caravan::CpmArgsTwo");

# a darkpan with Two and Three, which needs Two
my $pan = File::Temp::tempdir(CLEANUP => 1);
{
    require IO::Compress::Gzip;
    Path::Tiny::path("$pan/authors/id/L/LO/LOCAL")->mkpath;
    Path::Tiny::path("$pan/modules")->mkpath;
    Path::Tiny::path($_)->copy("$pan/authors/id/L/LO/LOCAL/") for $two, $three;
    my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n"
      . sprintf("%-40s %s  %s\n", "Caravan::CpmArgsThree", "0.03", "L/LO/LOCAL/Caravan-CpmArgsThree-0.03.tar.gz")
      . sprintf("%-40s %s  %s\n", "Caravan::CpmArgsTwo", "0.02", "L/LO/LOCAL/Caravan-CpmArgsTwo-0.02.tar.gz");
    IO::Compress::Gzip::gzip(\$text => "$pan/modules/02packages.details.txt.gz") or die;
}

subtest '--perl and --' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "--perl", Cwd::abs_path($^X), "--", $one, $two);
    is $app->exit_code, 0, "accepted" or diag $app->stderr;
    unlike $app->stderr, qr/^error:/m, "no error";
    is installed_version($lib, "Caravan-CpmArgsOne"), "0.01", "the target after --";
    is installed_version($lib, "Caravan-CpmArgsTwo"), "0.02", "and the next";
    ok module_file($lib, "Caravan::CpmArgsOne") && module_file($lib, "Caravan::CpmArgsTwo"), "their modules";

    $app->run("lib", "install", "-L", "lib", "--perl");
    isnt $app->exit_code, 0, "--perl needs a value";
    like $app->stderr, qr/a value is required for '--perl/, "and says so";
};

subtest '.meta: two read-only files' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", $two);
    is $app->exit_code, 0 or diag $app->stderr;
    my $meta = $lib->child("lib/perl5/$Config{archname}/.meta/Caravan-CpmArgsTwo-0.02");
    is_deeply [ sort map $_->basename, $meta->children ], [ "MYMETA.json", "install.json" ], "install.json and MYMETA.json";
    for my $f ("install.json", "MYMETA.json") {
        is sprintf("%o", (stat $meta->child($f))[2] & 07777), "444", "$f is read-only";
    }
    like $meta->child("install.json")->slurp, qr/"Caravan::CpmArgsTwo"/, "install.json's provides";
    my $ino = held_inode($meta->child("install.json"));

    # again over it: the read-only files are replaced
    $app->run("lib", "install", "-L", "lib", "--reinstall", $two);
    is $app->exit_code, 0, "a reinstall over them" or diag $app->stderr;
    isnt +(stat $meta->child("install.json"))[1], $ino, "install.json is a new file";
    is sprintf("%o", (stat $meta->child("install.json"))[2] & 07777), "444", "read-only again";
    is installed_version($lib, "Caravan-CpmArgsTwo"), "0.02";
};

subtest 'the cpanfile is read with the perl a plenv shim names' => sub {
    my $app = cli(clean => 1);
    my $root = Path::Tiny->tempdir;
    $root->child("versions")->mkpath;
    symlink Path::Tiny::path(Cwd::abs_path($^X))->parent->parent, $root->child("versions/main") or die $!;
    $root->child("version")->spew("main\n");
    # `plenv rehash`'s shims name their root
    $root->child("shims")->mkpath;
    my $log = $root->child("shim.log");
    $root->child("shims/perl")->spew(<<"SH");
#!/bin/sh
export PLENV_ROOT="$root"
echo "\$*" >> "$log"
exec "\$PLENV_ROOT/versions/main/bin/perl" "\$@"
SH
    chmod 0755, $root->child("shims/perl");
    $app->write_cpanfile("requires 'Caravan::CpmArgsThree';\n");
    local $ENV{PLENV_ROOT} = "$root";
    local $ENV{PATH} = "$root/shims:$ENV{PATH}";
    $app->run("install", "--local", "--default-index", "file://$pan");
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    is installed_version($local, "Caravan-CpmArgsThree"), "0.03", "the cpanfile is read: its module is installed";
    is installed_version($local, "Caravan-CpmArgsTwo"), "0.02", "with what it needs";
    my $ran = -e $log ? $log->slurp : "";
    unlike $ran, qr/cpanfile/i, "not through the shim" or diag $ran;
};

subtest '--reinstall builds the target again, not what it needs' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "--default-index", "file://$pan", "Caravan::CpmArgsThree");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed($lib)->{"Caravan-CpmArgsThree-0.03"}{pathname}, "L/LO/LOCAL/Caravan-CpmArgsThree-0.03.tar.gz", "from the darkpan";
    is installed_version($lib, "Caravan-CpmArgsTwo"), "0.02", "with its prerequisite";
    my $meta = $lib->child("lib/perl5/$Config{archname}/.meta");
    my $ino_one = held_inode($meta->child("Caravan-CpmArgsThree-0.03/install.json"));
    my $ino_two = (stat $meta->child("Caravan-CpmArgsTwo-0.02/install.json"))[1];

    $app->run("lib", "install", "-L", "lib", "--default-index", "file://$pan", "--reinstall", "Caravan::CpmArgsThree");
    is $app->exit_code, 0 or diag $app->stderr;
    my $log = $app->build_log;
    like $log, qr/^Built Caravan-CpmArgsThree-0\.03$/m, "the target is built again";
    unlike $log, qr/Caravan-CpmArgsTwo/, "what it needs isn't touched";
    isnt +(stat $meta->child("Caravan-CpmArgsThree-0.03/install.json"))[1], $ino_one, "installed again";
    is +(stat $meta->child("Caravan-CpmArgsTwo-0.02/install.json"))[1], $ino_two, "its prerequisite left as it was";
    is installed_version($lib, "Caravan-CpmArgsThree"), "0.03";
};

subtest 'a path target is recorded by its absolute file: URL' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    Path::Tiny::path($two)->copy($app->dir->child("Two.tar.gz"));
    $app->run("lib", "install", "-L", "lib", "./Two.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    my $abs = $app->dir->realpath;
    my $rec = installed($lib)->{"Caravan-CpmArgsTwo-0.02"};
    is $rec->{source}, "file:$abs/Two.tar.gz", "file:$abs/Two.tar.gz";
    is $rec->{target}, "./Two.tar.gz", "the target as written";
    is $rec->{version}, "0.02";
};

done_testing;
