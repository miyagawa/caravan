# caravan: what `caravan lib install` reports, all on stderr, next to what it installed: the
# dists built (and tested with -t) are installed and counted; a failure names the dist
# and its phase (configure, test, a module that doesn't resolve), the other targets are
# still installed, and it says where the build log is, or prints its end with --show-logs;
# -v adds each dist's steps without the build's own output. A cpanfile url is installed
# and recorded by its url, a relative file: one made absolute (PER-195). From what
# tests/caravan/t/cpm_output.t checked through `caravan cpm install`.
use strict;
use Test::More;
use Cwd ();
use Path::Tiny ();
use File::Temp ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

my $src = File::Temp::tempdir(CLEANUP => 1);
sub dist {
    my ($name, $version, %file) = @_;
    (my $module = $name) =~ s/-/::/g;
    (my $path = $module) =~ s{::}{/}g;
    my $dir = "$src/$name-$version";
    my %all = (
        "lib/$path.pm" => "package $module;\nour \$VERSION = '$version';\n1;\n",
        "Makefile.PL" => "use ExtUtils::MakeMaker; WriteMakefile(NAME => '$module', VERSION => '$version');\n",
        "t/ok.t" => "use Test::More tests => 1; ok 1, 'the test ran';\n",
        %file,
    );
    for my $f (keys %all) {
        Path::Tiny::path("$dir/$f")->parent->mkpath;
        Path::Tiny::path("$dir/$f")->spew($all{$f});
    }
    system("tar", "czf", "$src/$name-$version.tar.gz", "-C", $src, "$name-$version") == 0 or die;
    "$src/$name-$version.tar.gz";
}
my $good   = dist("Caravan-CpmGood", "0.01");
my $other  = dist("Caravan-CpmOther", "0.02");
my $broken = dist("Caravan-CpmBroken", "0.01", "Makefile.PL" => "die 'this dist does not configure';\n");
my $flunks = dist("Caravan-CpmFlunks", "0.01", "t/ok.t" => "use Test::More tests => 1; ok 0, 'this test fails';\n");

# what's in LIB: { dist => version }
sub dists { my $i = installed($_[0]); +{ map { $i->{$_}{dist} => $i->{$_}{version} } keys %$i } }

subtest 'the dists built, installed and counted, on stderr' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", $good, $other);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "", "nothing on stdout";
    is_deeply dists($lib), { "Caravan-CpmGood-0.01" => "0.01", "Caravan-CpmOther-0.02" => "0.02" }, "both installed";
    ok module_file($lib, "Caravan::CpmGood") && module_file($lib, "Caravan::CpmOther"), "their modules";
    my $log = $app->build_log;
    like $log, qr/^Built Caravan-CpmGood-0\.01$/m, "each is built";
    like $log, qr/^Built Caravan-CpmOther-0\.02$/m;
    like $app->stderr, qr/^Installed 2 dists into \Q@{[ $lib->realpath ]}\E /m, "then the count";

    $app->run("lib", "install", "-L", "lib", "-t", $other, "--reinstall");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->build_log, qr/^t\/ok\.t \.\. ok$/m, "-t: its tests run";
    is installed_version($lib, "Caravan-CpmOther"), "0.02", "and it's installed";
};

subtest 'a failure, without and with --show-logs' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "--no-show-logs", $broken, $good);
    isnt $app->exit_code, 0;
    is $app->stdout, "", "nothing on stdout";
    my $err = $app->stderr;
    is_deeply dists($lib), { "Caravan-CpmGood-0.01" => "0.01" }, "the other dist is installed, not the broken one";
    ok !module_file($lib, "Caravan::CpmBroken"), "nothing of it in the lib";
    like $err, qr/^! Configure failed for Caravan-CpmBroken-0\.01\. See (\S+) for details\.$/m, "the failure with its phase, and where the log is";
    my ($log) = $err =~ /See (\S+) for details/;
    like $log && Path::Tiny::path($log)->slurp, qr/this dist does not configure/, "which has its error";
    like $err, qr/^error: couldn't install \Q$broken\E$/m, "the failed target at the end";
    like $err, qr/^Installed 1 dist into /m, "and the count";
    unlike $err, qr/this dist does not configure/, "not the log itself";

    $app->run("lib", "install", "-L", "lib", "--show-logs", $broken);
    isnt $app->exit_code, 0;
    ok !module_file($lib, "Caravan::CpmBroken"), "not installed";
    like $app->stderr, qr/^Configuring Caravan-CpmBroken-0\.01 failed\. The end of its build log:$/m, "--show-logs: the end of the log";
    like $app->stderr, qr/^  \| this dist does not configure/m, "with the error";
    unlike $app->stderr, qr/^Installed /m, "nothing installed, no count";

    $app->run("lib", "install", "-L", "lib", "--no-show-logs", "-t", $flunks);
    isnt $app->exit_code, 0;
    ok !module_file($lib, "Caravan::CpmFlunks"), "a dist whose tests fail isn't installed";
    like $app->stderr, qr/^! \Q$flunks\E's tests failed\. See (\S+) for details\./m, "the failure is in its tests";
    my ($tlog) = $app->stderr =~ /tests failed\. See (\S+) for details/;
    like $tlog && Path::Tiny::path($tlog)->slurp, qr/Failed test 'this test fails'/, "the log has the failing test";

    $app->run("lib", "install", "-L", "lib", "Caravan::NoSuchModule");
    isnt $app->exit_code, 0;
    like $app->stderr, qr/^! Couldn't find module or a distribution Caravan::NoSuchModule$/m, "a module that doesn't resolve";
    like $app->stderr, qr/^error: couldn't install Caravan::NoSuchModule$/m, "and at the end";
    is_deeply dists($lib), { "Caravan-CpmGood-0.01" => "0.01" }, "the lib is as it was";
};

subtest '-v: each dist\'s steps' => sub {
    my $app = cli(clean => 1);
    my $lib = $app->dir->child("lib");
    $app->run("lib", "install", "-L", "lib", "-v", $good);
    is $app->exit_code, 0 or diag $app->stderr;
    my $err = $app->stderr;
    like $err, qr/^Fetching file:\/\/\Q@{[ Cwd::realpath($good) ]}\E \.\.\. OK$/m, "fetch";
    like $err, qr/^Configuring Caravan-CpmGood-0\.01 \.\.\. OK$/m, "configure";
    like $err, qr/^Building Caravan-CpmGood-0\.01 \.\.\. OK$/m, "build";
    like $err, qr/^Built Caravan-CpmGood-0\.01\nInstalled 1 dist into /m, "then the count";
    unlike $err, qr/Running Makefile\.PL|Writing Makefile/, "not the build's own output";
    is $app->stdout, "", "nothing on stdout";
    is installed_version($lib, "Caravan-CpmGood"), "0.01", "installed";
};

subtest "a cpanfile url: installed and recorded by the url, not the module (PER-195)" => sub {
    my $app = cli(clean => 1);
    Path::Tiny::path($other)->copy($app->dir->child("Caravan-CpmOther-0.02.tar.gz"));
    $app->write_cpanfile(<<"EOF");
requires 'Caravan::CpmGood', url => 'file://$good';
requires 'Caravan::CpmOther', url => 'file:Caravan-CpmOther-0.02.tar.gz';
EOF
    $app->run("install", "--local");
    is $app->exit_code, 0 or diag $app->stderr;
    my $local = $app->dir->child("local");
    is_deeply dists($local), { "Caravan-CpmGood-0.01" => "0.01", "Caravan-CpmOther-0.02" => "0.02" }, "both installed";
    my $here = Cwd::realpath($app->dir->stringify);
    my $i = installed($local);
    my $good_real = Cwd::realpath($good);
    is $i->{"Caravan-CpmGood-0.01"}{source}, "file:$good_real", "each by its url";
    is $i->{"Caravan-CpmOther-0.02"}{source}, "file:$here/Caravan-CpmOther-0.02.tar.gz", "a relative file: one made absolute";
    my $snap = $app->snapshot;
    is_deeply [ sort map $_->name, $snap->distributions ], [ "Caravan-CpmGood-0.01", "Caravan-CpmOther-0.02" ], "the snapshot names them by their releases"
      or diag $app->path("cpanfile.snapshot")->slurp;
    unlike $app->path("cpanfile.snapshot")->slurp, qr{Caravan::Cpm\w+-}, "not a name made of the module";
};

done_testing;
