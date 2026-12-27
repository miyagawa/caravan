# bead: `bead cpm install` takes --perl (bead's own, as README documents) and `--`, after
# which every argument is a module (Getopt::Long's end of options, as in cpm). The cpanfile
# is read with the perl a plenv shim on PATH names, not through the shim. Each dist's
# .meta/<dist> gets cpanm's two files, read-only, as ExtUtils::Install leaves them. As in
# cpm: `-` reads the modules from stdin (cpm #245); --reinstall installs a target again from
# its build, not building it and what it needs to build again (cpm #309); a path target is
# named by its absolute file:// URL; --experimental-config is read (its settings ignored,
# with a warning).
use strict;
use Test::More;
use File::Temp ();
use Config;
use Cwd ();
use Path::Tiny ();
use Bead::Test;
use Bead::Test::CLI 'carmel';

my $bead = Bead::Test::bead_bin();
delete @ENV{qw(BEAD_PERL PLENV_VERSION PLENV_DIR)};

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    system("mkdir", "-p", "$dir/lib/" . ($path =~ m{(.*)/} ? $1 : "")) == 0 or die;
    my %all = (
        "lib/$path.pm" => "package $module; our \$VERSION = '$version'; 1;\n",
        "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n",
    );
    for my $f (keys %all) {
        open my $fh, ">", "$dir/$f" or die "$dir/$f: $!";
        print $fh $all{$f};
    }
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $one = dist("Bead-CpmArgsOne", "0.01");
my $two = dist("Bead-CpmArgsTwo", "0.02");

subtest '--perl and --' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--perl", Cwd::abs_path($^X), "--", $one, $two);
    is $app->exit_code, 0, "accepted" or diag $app->stderr;
    unlike $app->stderr, qr/Unknown option/, "no unknown option";
    ok -f "$lib/lib/perl5/Bead/CpmArgsOne.pm", "the module before";
    ok -f "$lib/lib/perl5/Bead/CpmArgsTwo.pm", "and the one after";

    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--perl");
    isnt $app->exit_code, 0, "--perl needs a value";
    like $app->stderr, qr/^Option perl requires an argument$/m, "in Getopt::Long's words, as for cpm's own options";
};

subtest '.meta: two read-only files' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, $one);
    is $app->exit_code, 0 or diag $app->stderr;
    my $meta = "$lib/lib/perl5/$Config{archname}/.meta/Bead-CpmArgsOne-0.01";
    is_deeply [ sort map Path::Tiny::path($_)->basename, glob("$meta/*") ], [ "MYMETA.json", "install.json" ], "install.json and MYMETA.json";
    for my $f ("install.json", "MYMETA.json") {
        is sprintf("%o", (stat "$meta/$f")[2] & 07777), "444", "$f is read-only";
    }
    like Path::Tiny::path("$meta/install.json")->slurp, qr/"Bead::CpmArgsOne"/, "install.json's provides";

    # again over it: the read-only files are replaced
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--reinstall", $one);
    is $app->exit_code, 0, "a reinstall over them" or diag $app->stderr;
    ok -f "$meta/install.json";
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
    $app->write_file("cpanfile", "requires 'Bead::CpmArgsOne';\n");
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    local $ENV{PLENV_ROOT} = "$root";
    local $ENV{PATH} = "$root/shims:$ENV{PATH}";
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--resolver", "02packages,file://$src", "--mirror", "file://$src");
    like $app->stderr, qr/^Loading requirements from cpanfile/m, "the cpanfile is read" or diag $app->stderr;
    my $ran = -e $log ? $log->slurp : "";
    unlike $ran, qr/cpanfile/i, "not through the shim" or diag $ran;
};

# a darkpan with Bead-CpmArgsOne: CPAN releases can be reused from the artifact repository
my $pan = File::Temp::tempdir(CLEANUP => 1);
{
    require IO::Compress::Gzip;
    system("mkdir", "-p", "$pan/authors/id/L/LO/LOCAL", "$pan/modules") == 0 or die;
    system("cp", $one, "$pan/authors/id/L/LO/LOCAL/") == 0 or die;
    my $text = "File: 02packages.details.txt\nLine-Count: 1\n\n" . sprintf("%-40s %s  %s\n", "Bead::CpmArgsOne", "0.01", "L/LO/LOCAL/Bead-CpmArgsOne-0.01.tar.gz");
    IO::Compress::Gzip::gzip(\$text => "$pan/modules/02packages.details.txt.gz") or die;
}
my @pan = ("--resolver", "02packages,file://$pan");

subtest '- reads the modules from stdin' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    my $in = Path::Tiny->tempfile;
    $in->spew("# the modules\n\n  Bead::CpmArgsOne~0.01   $two\n");
    $app->cmd("sh", "-c", qq{env -u CI "\$0" cpm install -L "\$1" --resolver "\$2" - ignored < "\$3"}, $bead, $lib, "02packages,file://$pan", "$in");
    is $app->exit_code, 0, "installed" or diag $app->stderr;
    ok -f "$lib/lib/perl5/Bead/CpmArgsOne.pm", "a module from stdin";
    ok -f "$lib/lib/perl5/Bead/CpmArgsTwo.pm", "and a tarball on the same line";
    unlike $app->stderr, qr/FAIL/, "nothing failed";

    $in->spew("# nothing\n");
    $app->cmd("sh", "-c", qq{env -u CI "\$0" cpm install -L "\$1" - < "\$2"}, $bead, $lib, "$in");
    is $app->exit_code, 0, "no modules: nothing to do";
};

subtest '--reinstall installs the target again from its build' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, @pan, "Bead::CpmArgsOne");
    is $app->exit_code, 0 or diag $app->stderr;
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, @pan, "--reinstall", "Bead::CpmArgsOne");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/DONE fetch Bead-CpmArgsOne-0\.01 \(using prebuilt\)/, "--reinstall: from its build";
    like $app->stderr, qr/^1 distribution installed/m, "installed again";
};

subtest 'a path target is named by its absolute file:// URL' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    Path::Tiny::path($one)->copy($app->dir->child("One.tar.gz"));
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "./One.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    my $abs = $app->dir->realpath;
    like $app->stderr, qr{^DONE build file://\Q$abs\E/One\.tar\.gz$}m, "file://$abs/One.tar.gz" or diag $app->stderr;
};

subtest '--experimental-config' => sub {
    my $app = cli(clean => 1);
    my $lib = File::Temp::tempdir(CLEANUP => 1);
    $app->write_file("config.json", '{"distribution_custom":[{"match":"/Bead-CpmArgsOne-","config":{"configure_args":["X=1"]}}]}');
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--experimental-config", "config.json", $one);
    is $app->exit_code, 0, "accepted" or diag $app->stderr;
    like $app->stderr, qr/WARN bead ignores --experimental-config's distribution_custom \(1 entry\); use distroprefs/, "its settings ignored, with a warning";
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--experimental-config", "nope.json", $one);
    isnt $app->exit_code, 0, "a missing file is an error";
    $app->write_file("bad.json", "{");
    $app->cmd("env", "-u", "CI", $bead, "cpm", "install", "-L", $lib, "--experimental-config", "bad.json", $one);
    isnt $app->exit_code, 0, "so is a file that isn't JSON";
    like $app->stderr, qr/invalid json file, bad\.json/;
};

subtest '--help: the short page, with bead\'s additions and cpm\'s documentation' => sub {
    my $app = cli(clean => 1);
    $app->cmd($bead, "cpm", "install", "--help");
    is $app->exit_code, 0;
    like $app->stdout, qr/^Usage: cpm install /m;
    like $app->stdout, qr/^  --perl PERL +Install for another perl/m;
    like $app->stdout, qr{perldoc App::cpm, or\nhttps://metacpan.org/pod/App::cpm};
};

done_testing;
