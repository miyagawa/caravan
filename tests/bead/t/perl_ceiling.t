# bead: a release whose own META needs a newer perl than the cpanfile's requires 'perl'
# fails the install, before it's configured, with every such release listed and the
# cpanfile line that keeps an older one. Nothing older is picked for it. With no
# requires 'perl', the newest is built, fails, and the error says which line keeps an
# older one. The releases are a stand-in CPAN (Bead::Test::Web) whose newest needs perl
# 5.999, so this runs on any perl.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'bead';
use Bead::Test::Web;

my $web = Bead::Test::Web->new;
$web->release('Bead-Test-Ceiling', '1.0');
$web->release('Bead-Test-Ceiling', '2.0', perl => '5.999');
# its newest needs a newer perl too, but MetaCPAN doesn't know that release yet (a fresh
# upload): only its META says so, once it's fetched
$web->release('Bead-Test-CeilLate', '1.0');
$web->release('Bead-Test-CeilLate', '2.0', perl => '5.999', undated => 1);
# a dist that needs it: the engine finds that requirement as it builds
$web->release('Bead-Test-CeilUser', '1.0', requires => { 'Bead::Test::CeilLate' => 0 });
# one that needs a newer perl than the cpanfile's, and runs on the perl in use
$web->release('Bead-Test-CeilMid', '1.0');
$web->release('Bead-Test-CeilMid', '2.0', perl => '5.010');
local $ENV{BEAD_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
(my $version = `perl -e 'printf "%vd", \$^V'`) or plan skip_all => "perl doesn't run";

my $cpanfile = sub { "mirror '$mirror';\nrequires 'perl', '5.008001';\n" . join "", map "requires $_;\n", @_ };
my $too_new = sub {
    my($dist, $module, $v, $perl) = @_;
    qr/^  \Q$dist\E needs perl \Q$perl\E; to keep an older release: requires '\Q$module\E', '< \Q$v\E';$/m;
};
my $allows = qr/^error: the cpanfile's requires 'perl' allows perl 5\.008001, and$/m;
my $fix = qr/^Add that to the cpanfile, or raise requires 'perl'\.$/m;

subtest "bead install: the newest needs a newer perl than the cpanfile's" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->("'Bead::Test::CeilLate'"));
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^! Bead-Test-CeilLate-2\.0 needs perl 5\.999, and the cpanfile's requires 'perl' allows 5\.008001$/m, "by 2.0's META, once it's fetched" or diag $app->stderr;
    unlike $app->stderr, qr/^(?:Configuring|Building) .*CeilLate-2\.0/m, "before it's configured";
    like $app->stderr, $allows, "the error says the cpanfile's perl";
    like $app->stderr, $too_new->('Bead-Test-CeilLate-2.0', 'Bead::Test::CeilLate', '2.0', '5.999'), "the release and the line that keeps an older one" or diag $app->stderr;
    like $app->stderr, $fix, "and what to do";
    unlike $app->stderr, qr/CeilLate-1\.0/, "no older release is tried";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    # the line it gives
    $app->write_cpanfile($cpanfile->("'Bead::Test::CeilLate', '< 2.0'"));
    $app->run("install");
    is $app->exit_code, 0, "with it, the install takes 1.0" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-CeilLate-1\.0$/m, "and pins it";
    $app->run("exec", "perl", "-MBead::Test::CeilLate", "-e", 'print $Bead::Test::CeilLate::VERSION');
    is $app->stdout, "1.0", "exec loads it" or diag $app->stderr;
};

subtest "bead install: a dependency the engine finds, and two such releases at once" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->("'Bead::Test::CeilUser'", "'Bead::Test::CeilMid'"));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, $allows;
    like $app->stderr, $too_new->('Bead-Test-CeilLate-2.0', 'Bead::Test::CeilLate', '2.0', '5.999'), "the dependency's release" or diag $app->stderr;
    like $app->stderr, $too_new->('Bead-Test-CeilMid-2.0', 'Bead::Test::CeilMid', '2.0', '5.010'), "and the other, in the same run" or diag $app->stderr;
    is scalar(() = $app->stderr =~ /^error: the cpanfile's requires 'perl'/mg), 1, "in one list";
    like $app->stderr, qr/^error: Bead-Test-CeilUser-1\.0 \(for Bead::Test::CeilUser\) wasn't built: what it needs failed \(Bead::Test::CeilLate\)$/m, "and what needed it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "bead install: a build of a release that needs a newer perl than the cpanfile's" => sub {
    my $app = cli(clean => 1);
    # 2.0 runs on this perl, so it builds outside the project
    $app->run_ok("lib", "install", "-L", "l", "Bead::Test::CeilMid\@2.0");
    $app->write_cpanfile($cpanfile->("'Bead::Test::CeilMid'"));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, $too_new->('Bead-Test-CeilMid-2.0', 'Bead::Test::CeilMid', '2.0', '5.010'), "by its build's MYMETA" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "bead install with no requires 'perl': the newest needs a newer perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Bead::Test::Ceiling';\n");
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails: it doesn't run on this perl";
    like $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Bead-Test-Ceiling-2\.0/m, "after trying 2.0";
    like $app->stderr, qr/^error: Bead-Test-Ceiling-2\.0 \(for Bead::Test::Ceiling\) needs perl 5\.999, and the perl in use is \Q$version\E\. To keep an older release, add requires 'Bead::Test::Ceiling', '< 2\.0' to the cpanfile$/m, "says why, and the line that fixes it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

# bead update with 1.0 pinned, when a 2.0 MetaCPAN doesn't know yet appears: taken when it
# runs on the cpanfile's perl; the update fails, the snapshot as it was, when its META
# says it doesn't
for my $case ([ "fits", undef ], [ "needs a newer perl", "5.999" ]) {
    my($what, $perl) = @$case;
    for my $args ([], ["Bead::Test::CeilUp"], $perl ? (["Bead::Test::CeilUp\@2.0"]) : ()) {
        subtest "bead update @$args: a release MetaCPAN doesn't know yet that $what" => sub {
            my $web = Bead::Test::Web->new;
            $web->release('Bead-Test-CeilUp', '1.0');
            local $ENV{BEAD_TEST_WEB} = $web->dir;
            my $mirror = $web->mirror;
            my $app = cli(clean => 1);
            $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Bead::Test::CeilUp';\n");
            $app->run_ok("install");
            my $before = $app->dir->child('cpanfile.snapshot')->slurp;
            like $before, qr/^  Bead-Test-CeilUp-1\.0$/m, "1.0 is pinned";
            $web->release('Bead-Test-CeilUp', '2.0', undated => 1, $perl ? (perl => $perl) : ());
            $app->run("update", @$args);
            my $want = $perl ? "1.0" : "2.0";
            if ($perl) {
                isnt $app->exit_code, 0, "the update fails";
                like $app->stderr, $too_new->('Bead-Test-CeilUp-2.0', 'Bead::Test::CeilUp', '2.0', '5.999'), "saying why" or diag $app->stderr;
                is $app->dir->child('cpanfile.snapshot')->slurp, $before, "the snapshot is as it was";
            } else {
                is $app->exit_code, 0, "the update succeeds" or diag $app->stderr;
                like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Bead-Test-CeilUp-2\.0$/m, "the snapshot has 2.0";
            }
            $app->run("exec", "perl", "-MBead::Test::CeilUp", "-e", 'print $Bead::Test::CeilUp::VERSION');
            is $app->stdout, $want, "exec loads $want" or diag $app->stderr;
        };
    }
}

done_testing;
