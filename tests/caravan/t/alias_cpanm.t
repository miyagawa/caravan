# caravan cpanm, the cpanm alias: each cpanm form it keeps runs the main CLI's command
# (caravan lib install, or caravan lib installdeps for --installdeps .), checked by what it
# installed.
# PERL_CPANM_OPT and targets on stdin go through the same translation; any other option
# is refused, exit 2, naming the main-CLI form. caravan run as `cpanm` (a symlink) is the
# alias too.
use strict;
use Test::More;
use Path::Tiny ();
use IO::Compress::Gzip qw(gzip $GzipError);
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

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
my $two    = dist("Caravan-AcTwo", "0.02");
my $three  = dist("Caravan-AcThree", "0.03", prereq => "Caravan::AcTwo");
my $flunks = dist("Caravan-AcFlunks", "0.01", test => "use Test::More tests => 1; ok 0;\n");

my $pan = Path::Tiny->tempdir;
{
    my $authors = $pan->child('authors/id/L/LO/LOCAL');
    $authors->mkpath;
    $pan->child('modules')->mkpath;
    my $text = "File: 02packages.details.txt\nLine-Count: 2\n\n";
    for ([AcTwo => "0.02", $two], [AcThree => "0.03", $three]) {
        Path::Tiny::path($_->[2])->copy($authors);
        $text .= sprintf("%-40s %s  L/LO/LOCAL/%s\n", "Caravan::$_->[0]", $_->[1], Path::Tiny::path($_->[2])->basename);
    }
    gzip \$text => $pan->child('modules/02packages.details.txt.gz')->stringify or die $GzipError;
}
my @only = ("--mirror-only", "--mirror", "file://$pan");

subtest '-L DIR, -n, --mirror-only --mirror URL' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpanm", "-n", "-L", "lib", @only, "Caravan::AcThree");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Caravan-AcThree"), "0.03", "into -L DIR";
    is installed($lib)->{"Caravan-AcThree-0.03"}{pathname}, "L/LO/LOCAL/Caravan-AcThree-0.03.tar.gz", "from the mirror's index";
    is installed_version($lib, "Caravan-AcTwo"), "0.02", "with what it needs";

    # --mirror alone adds the index to CPAN's: a module only it has is found
    $app->run("cpanm", "-n", "-L", "lib2", "--mirror", "file://$pan", "Caravan::AcTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("lib2"), "Caravan-AcTwo"), "0.02", "--mirror URL";
};

subtest 'Module@VERSION and Module~RANGE' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpanm", "-n", "-L", "lib", @only, "Caravan::AcTwo\@0.02");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($lib, "Caravan-AcTwo"), "0.02", "\@VERSION";
    $app->run("cpanm", "-n", "-L", "lib3", @only, "Caravan::AcThree~0.03");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("lib3"), "Caravan-AcThree"), "0.03", "~VERSION";
    $app->run("cpanm", "-n", "-L", "lib4", @only, "Caravan::AcTwo~>= 0.05");
    isnt $app->exit_code, 0, "a range nothing satisfies fails";
    ok !$app->dir->child("lib4/lib/perl5/Caravan/AcTwo.pm")->exists, "and installs nothing";
};

subtest 'tests run unless -n; -f installs anyway' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("cpanm", "-L", "lib", $flunks);
    isnt $app->exit_code, 0, "a dist whose tests fail";
    ok !module_file($lib, "Caravan::AcFlunks"), "isn't installed";
    $app->run("cpanm", "-f", "-L", "lib", $flunks);
    is $app->exit_code, 0, "-f installs it" or diag $app->stderr;
    is installed_version($lib, "Caravan-AcFlunks"), "0.01";
    $app->run("cpanm", "-n", "-L", "lib2", $flunks);
    is $app->exit_code, 0, "-n: no tests" or diag $app->stderr;
};

subtest '--reinstall' => sub {
    my $app = cli(clean => 1);
    $app->run("cpanm", "-n", "-L", "lib", @only, "Caravan::AcTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    $app->run("cpanm", "-q", "-n", "-L", "lib", @only, "Caravan::AcTwo");
    like $app->stderr, qr/^Caravan::AcTwo is up to date\. \(0\.02\)$/m, "installed: up to date";
    $app->run("cpanm", "-q", "-n", "--reinstall", "-L", "lib", @only, "Caravan::AcTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stderr, qr/^Installed 1 dist into /m, "--reinstall installs it again";

    $app->write_cpanfile("requires 'Caravan::AcTwo';\n");
    $app->run("cpanm", "--reinstall", "--installdeps", ".");
    is $app->exit_code, 2, "not with --installdeps";
    like $app->stderr, qr/--reinstall isn't supported here, which is for installing modules/;
};

subtest 'a local directory' => sub {
    my $app = cli(clean => 1);
    system("cp", "-R", "$src/Caravan-AcTwo-0.02", $app->dir->child("Caravan-AcTwo-0.02")) == 0 or die;
    $app->run("cpanm", "-n", "-L", "lib", "./Caravan-AcTwo-0.02");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("lib"), "Caravan-AcTwo"), "0.02", "./DIR";
};

subtest 'file: URLs' => sub {
    my $app = cli(clean => 1);
    my $named = $app->dir->child("My Dist-0.02.tar.gz");
    Path::Tiny::path($two)->copy($named);
    (my $encoded = "$named") =~ s/ /%20/g;
    for my $url ("file://localhost$two", "file://$encoded", "file://me:s3cret\@localhost$two") {
        my $lib = $app->dir->child("l" . ++$app->{n});
        $app->run("cpanm", "-n", "-L", "$lib", $url);
        is $app->exit_code, 0, "$url" or diag $app->stderr;
        is installed_version($lib, "Caravan-AcTwo"), "0.02", "installed from the file";
    }
    $app->run("cpanm", "-n", "-L", "lib", "file://me:s3cret\@localhost/nowhere/Foo-1.0.tar.gz");
    is $app->exit_code, 2, "a file that isn't there";
    like $app->stderr, qr{^error: /nowhere/Foo-1\.0\.tar\.gz: no such file or directory$}m, "names the path";
    unlike $app->stderr, qr/s3cret/, "not the login";
};

subtest '--installdeps .' => sub {
    my $app = cli(clean => 1);
    $app->run("cpanm", "--installdeps", ".");
    is $app->exit_code, 2, "without a cpanfile, Makefile.PL or Build.PL";
    like $app->stderr, qr/^error: \. has no cpanfile, Makefile\.PL or Build\.PL$/m;

    $app->write_cpanfile("requires 'Caravan::AcThree';\n");
    $app->run("cpanm", "-n", "-L", "local", @only, "--installdeps", ".");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("local"), "Caravan-AcThree"), "0.03", "-L local: into local/";
    ok !$app->dir->child("cpanfile.snapshot")->exists, "caravan lib installdeps: no snapshot";
    $app->run("cpanm", "-n", "-L", "elsewhere", @only, "--installdeps", ".");
    is $app->exit_code, 0, "-L DIR" or diag $app->stderr;
    is installed_version($app->dir->child("elsewhere"), "Caravan-AcThree"), "0.03", "into DIR";

    # a Makefile.PL and no cpanfile: what MYMETA requires
    my $mm = cli(clean => 1);
    $mm->write_file("Makefile.PL", "use ExtUtils::MakeMaker; WriteMakefile(NAME => 'My::App', VERSION => '1', PREREQ_PM => { 'Caravan::AcThree' => 0 });\n");
    $mm->run("cpanm", "-n", "-L", "local", @only, "--installdeps", ".");
    is $mm->exit_code, 0 or diag $mm->stderr;
    is installed_version($mm->dir->child("local"), "Caravan-AcThree"), "0.03", "Makefile.PL's requirement";

    # the dependencies' tests run unless -n, as for modules; -f installs anyway
    $app->write_cpanfile("requires 'Caravan::AcFlunks', url => 'file://$flunks';\n");
    $app->run("cpanm", "-L", "tested", "--installdeps", ".");
    is $app->exit_code, 1, "--installdeps: the tests run, and fail";
    ok !installed_version($app->dir->child("tested"), "Caravan-AcFlunks"), "not installed";
    for my $opts (["-n"], ["-f"]) {
        $app->run("cpanm", @$opts, "-L", "local", "--installdeps", ".");
        is $app->exit_code, 0, "@$opts --installdeps" or diag $app->stderr;
        is installed_version($app->dir->child("local"), "Caravan-AcFlunks"), "0.01", "@$opts: installed";
    }
};

subtest 'refused options' => sub {
    my $app = cli(clean => 1);
    for (["--scandeps", qr/Use `caravan tree` or `caravan info` in a project, or `caravan lib info` or/], ["-U", qr/Use `caravan lib uninstall/], ["--bogus", qr/Run `caravan cpanm --help`/]) {
        my ($opt, $hint) = @$_;
        $app->run("cpanm", $opt, "Caravan::AcTwo");
        is $app->exit_code, 2, "$opt: exit 2";
        like $app->stderr, qr/^caravan cpanm: \Q$opt\E isn't supported/m;
        like $app->stderr, $hint, "naming the main-CLI form";
    }
};

subtest 'PERL_CPANM_OPT' => sub {
    my $app = cli(clean => 1);
    local $ENV{PERL_CPANM_OPT} = "-n -L optlib --mirror-only --mirror file://$pan";
    $app->run("cpanm", "Caravan::AcTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("optlib"), "Caravan-AcTwo"), "0.02", "its options are the command line's";
    local $ENV{PERL_CPANM_OPT} = "--self-upgrade";
    $app->run("cpanm", "Caravan::AcTwo");
    is $app->exit_code, 2, "and refused the same way";
};

subtest 'targets from stdin' => sub {
    my $app = cli(clean => 1);
    my $caravan = Caravan::Test::caravan_bin();
    $app->write_file("targets", "# outdated\n#\n  Caravan::AcTwo   # one\nCaravan::AcThree\n\n");
    $app->cmd("sh", "-c", qq{"$caravan" cpanm -n -q -L lib --mirror-only --mirror "file://$pan" < targets});
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("lib"), "Caravan-AcTwo"), "0.02", "each target is installed";
    is installed_version($app->dir->child("lib"), "Caravan-AcThree"), "0.03";

    # nothing outdated: nothing to do, and nothing said
    $app->write_file("comments", "# nothing\n\n");
    for my $empty ("/dev/null", "comments") {
        $app->cmd("sh", "-c", qq{"$caravan" cpanm < $empty});
        is $app->exit_code, 0, "no targets in $empty: exit 0";
        is $app->stdout . $app->stderr, "", "and no output";
    }
};

subtest 'caravan run as cpanm, cpm, carton or carmel' => sub {
    my $app = cli(clean => 1);
    my $bin = $app->dir->child("bin");
    $bin->mkpath;
    for my $tool (qw(cpanm cpm carton carmel)) {
        symlink(Caravan::Test::caravan_bin(), $bin->child($tool)) or die "symlink: $!";
        $app->cmd($bin->child($tool), "--help");
        is $app->exit_code, 0;
        like $app->stdout, qr/^caravan $tool - an? \w+ alias/i, "$tool --help is the alias's";
    }
    $app->cmd($bin->child("cpanm"), "-n", "-L", "lib", @only, "Caravan::AcTwo");
    is $app->exit_code, 0 or diag $app->stderr;
    is installed_version($app->dir->child("lib"), "Caravan-AcTwo"), "0.02", "a cpanm symlink installs";
};

done_testing;
