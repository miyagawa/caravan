# bead cpm, the cpm alias: each cpm install form it keeps runs the main CLI's command,
# checked by what it installed: modules with -L DIR (default local/) or -g (bead lib
# install), no modules with a cpanfile (bead install --local), -w N (-j N), --test (-t)
# and --mirror URL (-i URL; a relative file: one from the working directory). Other options
# are refused, exit 2, naming the main-CLI form.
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
my @pan = ("--mirror", "file://$pan");

subtest 'modules: into local/ by default' => sub {
    my $app = cli(clean => 1);
    $app->run("cpm", "install", @pan, "Bead::CpmAliasTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Bead-CpmAliasTwo"), "0.02", "bead lib install -L local";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "not a project install";
};

subtest '-L DIR with modules, and --mirror URL' => sub {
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
    $app->run("cpm", "install");
    is $app->exit_code, 2, "without a cpanfile";
    like $app->stderr, qr/^bead cpm: install needs a cpanfile/m;

    $app->write_cpanfile("requires 'Bead::CpmAliasThree';\n");
    $app->run("cpm", "install", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    is installed_version($local, "Bead-CpmAliasThree"), "0.03", "the cpanfile's module, into local/";
    is installed_version($local, "Bead-CpmAliasTwo"), "0.02", "with what it needs";
    like $app->dir->child("cpanfile.snapshot")->slurp, qr/^  Bead-CpmAliasThree-0\.03$/m, "bead install: the snapshot";

    my $other = cli(clean => 1);
    $other->write_file("other.cpanfile", "requires 'Bead::CpmAliasTwo';\n");
    $other->run("cpm", "install", "--cpanfile", "other.cpanfile", @pan);
    is $other->exit_code, 0 or diag $other->stderr;
    ok $other->dir->child("other.cpanfile.snapshot")->exists, "--cpanfile FILE: bead install --cpanfile FILE";
    is installed_version($other->dir->child("local"), "Bead-CpmAliasTwo"), "0.02", "into local/";

    # --no-test is taken (bead install runs no tests); --with-develop copies the develop
    # requirements; --test without modules is refused
    {
        my $t = cli(clean => 1);
        $t->write_cpanfile("requires 'Bead::CpmAliasFlunks', url => 'file://$flunks';\non develop => sub { requires 'Bead::CpmAliasTwo' };\n");
        $t->run("cpm", "install", "--no-test", "--with-develop", @pan);
        is $t->exit_code, 0, "--no-test: no tests" or diag $t->stderr;
        is installed_version($t->dir->child("local"), "Bead-CpmAliasFlunks"), "0.01";
        is installed_version($t->dir->child("local"), "Bead-CpmAliasTwo"), "0.02", "--with-develop: into local/ too";
        $t->run("cpm", "install", "--test", @pan);
        is $t->exit_code, 2, "--test with a cpanfile";
        like $t->stderr, qr/^bead cpm: --test with a cpanfile isn't supported\. Run bead test-deps after bead install$/m;
    }

    $app->run("cpm", "install", "-L", "elsewhere", @pan);
    is $app->exit_code, 2, "-L DIR other than local/, without modules";
    like $app->stderr, qr/Use `bead install --local`/;
};

subtest 'refused options' => sub {
    my $app = cli(clean => 1);
    for (["--resolver", "02packages,file://$pan", qr/Use `bead lib install -i URL` or `--default-index URL`/],
         ["--target-perl", "5.36", qr/`bead lib install --perl VERSION`/],
         ["--bogus", undef, qr/Run `bead cpm --help`/]) {
        my ($opt, $value, $hint) = @$_;
        $app->run("cpm", "install", $opt, (defined $value ? $value : ()), "Bead::CpmAliasTwo");
        is $app->exit_code, 2, "$opt: exit 2";
        like $app->stderr, qr/^bead cpm: \Q$opt\E isn't supported/m;
        like $app->stderr, $hint, "naming the main-CLI form";
    }
    $app->run("cpm", "upgrade");
    is $app->exit_code, 2, "a command it doesn't keep";
    like $app->stderr, qr/^bead cpm: `cpm upgrade` isn't supported/m;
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
