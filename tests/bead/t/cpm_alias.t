# bead: the cpm argv forms the `bead cpm` migration alias keeps and maps to the main CLI
# (docs/plans/front-end-migration-aliases.md, the cpm row): modules with -L DIR, -g, no
# modules with a cpanfile, -w N, --test, --mirror URL (a relative file: one from the
# working directory) and --resolver 02packages,URL. Each is checked by what it installed.
# The forms come from what cpm_args.t, cpm_output.t, cpm_cpanfile_file_mirror.t and
# cpm_use_install_command.t ran through `bead cpm install`.
use strict;
use Test::More;
use Path::Tiny ();
use File::Temp ();
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::LibDir;
use IO::Compress::Gzip qw(gzip $GzipError);

my $src = Path::Tiny->tempdir;
sub dist {
    my ($name, $version, %opt) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = $src->child("$name-$version");
    my $prereq = $opt{prereq} ? "PREREQ_PM => { '$opt{prereq}' => 0 }," : "";
    my %all = (
        "lib/$path.pm" => "package $module;\nour \$VERSION = '$version';\n1;\n",
        "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version', $prereq);\n",
        "t/ok.t" => $opt{test} || "use Test::More tests => 1; ok 1;\n",
    );
    for my $f (keys %all) {
        $dir->child($f)->parent->mkpath;
        $dir->child($f)->spew($all{$f});
    }
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $two    = dist("Bead-CpmAliasTwo", "0.02");
my $three  = dist("Bead-CpmAliasThree", "0.03", prereq => "Bead::CpmAliasTwo");
my $flunks = dist("Bead-CpmAliasFlunks", "0.01", test => "use Test::More tests => 1; ok 0;\n");

# a darkpan at DIR with the given releases
sub darkpan {
    my ($root, @dists) = @_;
    my $authors = $root->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    $root->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: " . @dists . "\n\n";
    for my $d (sort @dists) {
        Path::Tiny::path($d)->copy($authors);
        my $file = Path::Tiny::path($d)->basename;
        (my $module = $file) =~ s/-[\d.]+\.tar\.gz$//;
        my ($version) = $file =~ /-([\d.]+)\.tar\.gz$/;
        $module =~ s/-/::/g;
        $text .= sprintf("%-40s %s  %s\n", $module, $version, "L/LO/LOCAL/$file");
    }
    gzip \$text => $root->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
my $pan = Path::Tiny->tempdir;
darkpan($pan, $two, $three);
my @pan = ("--resolver", "02packages,file://$pan", "--mirror", "file://$pan");

subtest '-L DIR with modules, --resolver 02packages,URL and --mirror URL' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpm", "install", "-L", "lib", @pan, "Bead::CpmAliasThree");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Bead-CpmAliasThree"), "0.03", "into -L DIR";
    is installed($lib)->{"Bead-CpmAliasThree-0.03"}{pathname}, "L/LO/LOCAL/Bead-CpmAliasThree-0.03.tar.gz", "from the index";
    is installed_version($lib, "Bead-CpmAliasTwo"), "0.02", "with what it needs";
};

subtest 'no modules: the cpanfile' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::CpmAliasThree';\n");
    $app->run("cpm", "install", "-L", "local", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    is installed_version($local, "Bead-CpmAliasThree"), "0.03", "the cpanfile's module, into local/";
    is installed_version($local, "Bead-CpmAliasTwo"), "0.02", "with what it needs";
};

subtest '-w N and --test' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpm", "install", "-L", "lib", "-w", "2", "--test", $flunks);
    isnt $app->exit_code, 0, "--test: a dist whose tests fail";
    ok !module_file($lib, "Bead::CpmAliasFlunks"), "isn't installed";
    $app->run("cpm", "install", "-L", "lib", "-w", "2", $flunks);
    is $app->exit_code, 0, "without --test it is" or diag $app->stderr;
    is installed_version($lib, "Bead-CpmAliasFlunks"), "0.01";
    $app->run("cpm", "install", "-L", "lib", "-w", "2", "--test", $two);
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Bead-CpmAliasTwo"), "0.02", "--test: one whose tests pass is";
};

subtest '-g: the site library' => sub {
    my $app = cli(clean => 1);
    my $site = $app->dir->child('site');
    local $ENV{BEAD_TEST_SITE_DIR} = "$site";
    $app->run("cpm", "install", "-g", $two);
    is $app->exit_code, 0 or diag $app->stderr;
    ok $site->child('lib/perl5/Bead/CpmAliasTwo.pm')->exists, "into the site library";
    is installed_version($site, "Bead-CpmAliasTwo"), "0.02";
    ok !$app->dir->child('local')->exists, "not local/";
};

subtest '--mirror file:DIR: relative to the working directory' => sub {
    my $app = cli(clean => 1);
    darkpan($app->dir->child('app/cli pan'), $two);
    $app->run_in_dir('app', 'cpm', 'install', '-L', 'lib', '--mirror', 'file:cli%20pan', 'Bead::CpmAliasTwo');
    is $app->exit_code, 0 or diag $app->stderr;
    my $lib = $app->dir->child('app/lib');
    is installed_version($lib, "Bead-CpmAliasTwo"), "0.02", "installed from it";
    is installed($lib)->{"Bead-CpmAliasTwo-0.02"}{pathname}, "L/LO/LOCAL/Bead-CpmAliasTwo-0.02.tar.gz";
};

done_testing;
