# caravan cpm, the cpm alias: each cpm install form it keeps runs the main CLI's command,
# checked by what it installed: modules with -L DIR (default local/) or -g (caravan lib
# install), no modules (caravan lib installdeps -L DIR, the checkout's cpanfile or
# Makefile.PL), -w N (-j N), --test (-t)
# and --mirror URL (-i URL; a relative file: one from the working directory). Other options
# are refused, exit 2, naming the main-CLI form.
use strict;
use Test::More;
use Path::Tiny ();
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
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
my $two    = dist("Caravan-CpmAliasTwo", "0.02");
my $three  = dist("Caravan-CpmAliasThree", "0.03", prereq => "Caravan::CpmAliasTwo");
my $flunks = dist("Caravan-CpmAliasFlunks", "0.01", test => "use Test::More tests => 1; ok 0;\n");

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
    $app->run("cpm", "install", @pan, "Caravan::CpmAliasTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-CpmAliasTwo"), "0.02", "caravan lib install -L local";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "not a project install";
};

subtest '-L DIR with modules, and --mirror URL' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpm", "install", "-L", "lib", @pan, "Caravan::CpmAliasThree");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Caravan-CpmAliasThree"), "0.03", "into -L DIR";
    is installed($lib)->{"Caravan-CpmAliasThree-0.03"}{pathname}, "L/LO/LOCAL/Caravan-CpmAliasThree-0.03.tar.gz", "from the index";
    is installed_version($lib, "Caravan-CpmAliasTwo"), "0.02", "with what it needs";
};

subtest 'no modules: the checkout\'s dependencies' => sub {
    my $app = cli(clean => 1);
    $app->run("cpm", "install");
    is $app->exit_code, 2, "without a cpanfile, Makefile.PL or Build.PL";
    like $app->stderr, qr/^error: \. has no cpanfile, Makefile\.PL or Build\.PL$/m;

    $app->write_cpanfile("requires 'Caravan::CpmAliasThree';\n");
    $app->run("cpm", "install", @pan);
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    is installed_version($local, "Caravan-CpmAliasThree"), "0.03", "the cpanfile's module, into local/";
    is installed_version($local, "Caravan-CpmAliasTwo"), "0.02", "with what it needs";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "caravan lib installdeps: no snapshot";
    ok !$app->dir->child(".caravan")->exists, "no .caravan/";

    my $other = cli(clean => 1);
    $other->write_file("other.cpanfile", "requires 'Caravan::CpmAliasTwo';\n");
    $other->run("cpm", "install", "--cpanfile", "other.cpanfile", @pan);
    is $other->exit_code, 0 or diag $other->stderr;
    ok !$other->dir->child("other.cpanfile.snapshot")->exists, "--cpanfile FILE: no snapshot";
    is installed_version($other->dir->child("local"), "Caravan-CpmAliasTwo"), "0.02", "into local/";

    # a Makefile.PL and no cpanfile: its requirements, as MYMETA has them
    my $mm = cli(clean => 1);
    $mm->write_file("Makefile.PL", "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'My::App', VERSION => '1', PREREQ_PM => { 'Caravan::CpmAliasThree' => 0 });\n");
    $mm->run("cpm", "install", @pan);
    is $mm->exit_code, 0 or diag $mm->stderr;
    is installed_version($mm->dir->child("local"), "Caravan-CpmAliasThree"), "0.03", "Makefile.PL's requirement, into local/";
    ok !installed_version($mm->dir->child("local"), "My-App"), "not the checkout";

    # --no-test and --with-test are taken; --with-develop installs the develop requirements;
    # --test runs the dependencies' tests
    {
        my $t = cli(clean => 1);
        $t->write_cpanfile("requires 'Caravan::CpmAliasFlunks', url => 'file://$flunks';\non develop => sub { requires 'Caravan::CpmAliasTwo' };\n");
        $t->run("cpm", "install", "--no-test", "--with-test", "--with-develop", @pan);
        is $t->exit_code, 0, "--no-test: no tests" or diag $t->stderr;
        is installed_version($t->dir->child("local"), "Caravan-CpmAliasFlunks"), "0.01";
        is installed_version($t->dir->child("local"), "Caravan-CpmAliasTwo"), "0.02", "--with-develop: into local/ too";
        $t->run("cpm", "install", "-L", "tested", "--test", @pan);
        is $t->exit_code, 1, "--test: its tests fail";
        ok !installed_version($t->dir->child("tested"), "Caravan-CpmAliasFlunks"), "and it isn't installed";
    }

    $app->run("cpm", "install", "-L", "elsewhere", @pan);
    is $app->exit_code, 0, "-L DIR, without modules" or diag $app->stderr;
    is installed_version($app->dir->child("elsewhere"), "Caravan-CpmAliasThree"), "0.03", "into DIR";
};

subtest 'refused options' => sub {
    my $app = cli(clean => 1);
    for (["--resolver", "02packages,file://$pan", qr/Use `caravan lib install -i URL` or `--default-index URL`/],
         ["--target-perl", "5.36", qr/`caravan lib install --perl VERSION`/],
         ["--bogus", undef, qr/Run `caravan cpm --help`/]) {
        my ($opt, $value, $hint) = @$_;
        $app->run("cpm", "install", $opt, (defined $value ? $value : ()), "Caravan::CpmAliasTwo");
        is $app->exit_code, 2, "$opt: exit 2";
        like $app->stderr, qr/^caravan cpm: \Q$opt\E isn't supported/m;
        like $app->stderr, $hint, "naming the main-CLI form";
    }
    $app->run("cpm", "upgrade");
    is $app->exit_code, 2, "a command it doesn't keep";
    like $app->stderr, qr/^caravan cpm: `cpm upgrade` isn't supported/m;
};

subtest '-w N and --test' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpm", "install", "-L", "lib", "-w", "2", "--test", $flunks);
    isnt $app->exit_code, 0, "--test: a dist whose tests fail";
    ok !module_file($lib, "Caravan::CpmAliasFlunks"), "isn't installed";
    $app->run("cpm", "install", "-L", "lib", "-w", "2", $flunks);
    is $app->exit_code, 0, "without --test it is" or diag $app->stderr;
    is installed_version($lib, "Caravan-CpmAliasFlunks"), "0.01";
    $app->run("cpm", "install", "-L", "lib", "-w", "2", "--test", $two);
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Caravan-CpmAliasTwo"), "0.02", "--test: one whose tests pass is";
};

subtest '-g: the site library' => sub {
    my $app = cli(clean => 1);
    my $site = $app->dir->child('site');
    local $ENV{CARAVAN_TEST_SITE_DIR} = "$site";
    $app->run("cpm", "install", "-g", $two);
    is $app->exit_code, 0 or diag $app->stderr;
    ok $site->child('lib/perl5/Caravan/CpmAliasTwo.pm')->exists, "into the site library";
    is installed_version($site, "Caravan-CpmAliasTwo"), "0.02";
    ok !$app->dir->child('local')->exists, "not local/";
};

subtest '--mirror file:DIR: relative to the working directory' => sub {
    my $app = cli(clean => 1);
    darkpan($app->dir->child('app/cli pan'), $two);
    $app->run_in_dir('app', 'cpm', 'install', '-L', 'lib', '--mirror', 'file:cli%20pan', 'Caravan::CpmAliasTwo');
    is $app->exit_code, 0 or diag $app->stderr;
    my $lib = $app->dir->child('app/lib');
    is installed_version($lib, "Caravan-CpmAliasTwo"), "0.02", "installed from it";
    is installed($lib)->{"Caravan-CpmAliasTwo-0.02"}{pathname}, "L/LO/LOCAL/Caravan-CpmAliasTwo-0.02.tar.gz";
};

done_testing;
