# caravan: a script's own environment (PER-72) is the one for its modules and the perl that runs
# it, and is used only while it's still as installed (PER-160): another perl gets another
# environment, a build gone from the artifact repository is built again, --with reads a spec
# as caravan add does, and a script run as `caravan run ./tool` runs once.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use JSON::PP ();
use Cwd ();

delete $ENV{CARAVAN_PERL};

# a stand-in for public CPAN (Caravan::Test::Web), so the latest Try::Tiny stays 0.32 when CPAN
# has a newer one
my $web = Caravan::Test::Web->new;
$web->release('Try-Tiny', $_) for '0.30', '0.31', '0.32';
$web->release('Class-Tiny', '1.008');
$web->public_index;
local $ENV{CARAVAN_TEST_WEB} = $web->dir;

my $block = sub { "=begin cpanfile\n\n$_[0]\n=end cpanfile\n\n=cut\n\n" };
my $probe = 'print eval { require Try::Tiny; 1 } ? "Try::Tiny $Try::Tiny::VERSION\n" : "no Try::Tiny\n"; print "perl $]\n";';
my $envs = sub {
    my $app = shift;
    my $scripts = $app->dir->child(".state/caravan-home/scripts");
    [ map { JSON::PP::decode_json($_->child(".caravan/env.json")->slurp_raw) } grep { $_->child(".caravan/env.json")->exists } $scripts->children ];
};

subtest "a build listed in env.json gone: the next run builds it again" => sub {
    my $app = cli(clean => 1);
    $app->write_file("app.pl", $block->("requires 'Try::Tiny';\n") . "$probe\n");
    $app->run("run", "app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stdout, qr/^Try::Tiny 0\.32$/m;
    my ($env) = @{ $envs->($app) };
    my ($lib) = grep m{/Try-Tiny-[^/]+/}, @{ $env->{inc} };
    ok $lib, "env.json lists Try::Tiny's build" or return;
    my $build = Path::Tiny::path($lib);
    $build = $build->parent until $build->basename =~ /^Try-Tiny-/ || $build->is_rootdir;
    $build->remove_tree({ safe => 0 });
    ok !$build->exists, "the build is gone";

    $app->run("run", "app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stdout, qr/^Try::Tiny 0\.32$/m, "the script still has its module";
    like $app->stderr, qr/out of date: a build it uses is gone/, "and says why it installs";
    ok -d $lib, "the build is back";
};

subtest "the same script under two perls: two environments" => sub {
    my $scratch = Caravan::Test::scratch_perl() or plan skip_all => "needs a scratch perl (tests/.scratch-perl)";
    my $app = cli(clean => 1);
    $app->write_file("app.pl", $block->("requires 'Try::Tiny';\n") . "$probe\n");
    $app->run("run", "app.pl");
    is $app->exit_code, 0 or diag $app->stderr;
    my ($first) = $app->stdout =~ /^perl (\S+)$/m;
    my $other = `$scratch -e 'print \$]'`;
    plan skip_all => "the scratch perl is the PATH perl's version ($first)" if $first eq $other;

    my $bin = Path::Tiny::path($scratch)->parent;
    {
        local $ENV{PATH} = "$bin:$ENV{PATH}";
        $app->run("run", "app.pl");
    }
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "Try::Tiny 0.32\nperl $other\n", "the script runs with the other perl, its module too";
    unlike $app->stderr, qr/installed for perl/, "not the first perl's environment";
    my @envs = @{ $envs->($app) };
    is scalar @envs, 2, "an environment for each perl";
    ok((grep { $_->{perl}{path} eq Cwd::abs_path($scratch) } @envs), "one is the scratch perl's")
      or diag explain [ map $_->{perl}, @envs ];

    $app->run("run", "app.pl");
    is $app->stdout, "Try::Tiny 0.32\nperl $first\n", "back on the first perl, its own environment";
    is $app->stderr, "", "still installed";
};

subtest "--with reads a spec as caravan add does" => sub {
    my $app = cli(clean => 1);
    my $v = 'print "$Try::Tiny::VERSION\n" if require Try::Tiny';
    $app->run("run", "--with", 'Try::Tiny@0.31', "-e", $v);
    is $app->exit_code, 0 or diag $app->stderr;
    is $app->stdout, "0.31\n", 'Foo@1.0: exactly that version';
    $app->run("run", "--with", "Try::Tiny>=0.30,<0.32", "-e", $v);
    is $app->stdout, "0.31\n", "a range without spaces";
    $app->run("run", "--with", "Try::Tiny~0.30", "-e", $v);
    is $app->exit_code, 2;
    like $app->stderr, qr/'Try::Tiny>=0\.30'/, "Foo~1.0 is refused, as in add, with the spelling that works";
    $app->run("run", "--with", "1Foo", "-e", "1");
    is $app->exit_code, 2;
    like $app->stderr, qr/not a module name: 1Foo/, "a name starting with a digit isn't a module's";
    ok !$app->dir->child(".state/caravan-home/scripts")->exists
      || !grep({ $_->child("cpanfile")->exists && $_->child("cpanfile")->slurp =~ /~|1Foo/ } $app->dir->child(".state/caravan-home/scripts")->children),
      "no cpanfile written for them";
};

subtest "caravan run ./tool runs it once" => sub {
    my $app = cli(clean => 1);
    # no caravan on PATH: a second caravan, from the #! line, would fail
    local $ENV{PATH} = join ":", grep { !-x "$_/caravan" } split /:/, $ENV{PATH};
    $app->write_file("tool", "#!/usr/bin/env -S caravan run --script\n" . $block->("requires 'Try::Tiny';\n") . 'print "$0 @ARGV\n";' . "$probe\n");
    chmod 0755, $app->dir->child("tool");
    $app->run("run", "./tool", "x");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stdout, qr{\A\./tool x\nTry::Tiny 0\.32\n}, "a block and caravan's #!, run with caravan run";

    $app->write_file("bare", $block->("requires 'Try::Tiny';\n") . 'print "$0 @ARGV\n";' . "$probe\n");
    chmod 0755, $app->dir->child("bare");
    $app->run("run", "./bare", "y");
    is $app->exit_code, 0 or diag $app->stderr;
    like $app->stdout, qr{\A\./bare y\nTry::Tiny 0\.32\n}, "a block and no #!: perl runs it, not the shell";

    # in a project, a --script #! is a script's own environment, as its #! line says
    my $proj = cli(clean => 1);
    $proj->write_cpanfile("requires 'Class::Tiny';\n");
    $proj->run_ok("install");
    $proj->write_file("tool", "#!/usr/bin/env -S caravan run --script\n" . 'print eval { require Class::Tiny; 1 } ? "Class::Tiny\n" : "no Class::Tiny\n";' . "\n");
    chmod 0755, $proj->dir->child("tool");
    $proj->run("run", "./tool");
    is $proj->exit_code, 0 or diag $proj->stderr;
    is $proj->stdout, "no Class::Tiny\n", "caravan run --script's own environment, run once";
    $proj->write_file("tool2", "#!/usr/bin/env -S caravan run\n" . 'print eval { require Class::Tiny; 1 } ? "Class::Tiny\n" : "no Class::Tiny\n";' . "\n");
    chmod 0755, $proj->dir->child("tool2");
    $proj->run("run", "./tool2");
    is $proj->exit_code, 0 or diag $proj->stderr;
    is $proj->stdout, "Class::Tiny\n", "a caravan run #! in a project: the project's, run once";
};

done_testing;
