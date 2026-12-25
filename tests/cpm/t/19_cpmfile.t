use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;
use Bead::Test::Cpm;
use Path::Tiny;
use File::pushd 'tempd';

subtest basic => sub () {
    my $cpmfile = Path::Tiny->tempfile;
    $cpmfile->spew(<<'EOF');
prereqs:
    runtime:
        requires:
            File::pushd: { version: '== 1.014' }
features:
    hoge:
        prereqs:
            runtime:
                requires:
                    common::sense: { version: '== 3.75' }
EOF

    my $r = cpm_install "--cpmfile", $cpmfile;
    ok $r->installed_like(qr/^File-pushd-1\.014$/); # ported: was a cpm log match
    unlike $r->err, qr/common-sense/;

    $r = cpm_install "--feature", "hoge", "--cpmfile", $cpmfile;
    ok $r->installed_like(qr/^File-pushd-1\.014$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^common-sense-3\.75$/); # ported: was a cpm log match
};

subtest git => sub () {
    my $cpmfile = Path::Tiny->tempfile;
    $cpmfile->spew(<<'___');
prereqs:
    runtime:
        requires:
            CPAN::Mirror::Tiny: { version: '< 0.05' }
            HTTP::Tinyish: { version: '== 0.06' }
            App::ChangeShebang: { git: 'https://github.com/skaji/change-shebang', ref: '0.05' }
            Try::Tiny: { url: 'https://cpan.metacpan.org/authors/id/E/ET/ETHER/Try-Tiny-0.30.tar.gz' }
___

    with_same_local {
        my $r = cpm_install "--cpmfile", "$cpmfile";
        is $r->exit, 0 or diag $r->err;
        ok $r->installed_like(qr/^CPAN-Mirror-Tiny-0\.04$/); # ported: was a cpm log match
        ok $r->installed_like(qr/^HTTP-Tinyish-0\.06$/); # ported: was a cpm log match
        ok $r->installed_like(qr/^App-ChangeShebang-/); # ported: was a cpm log match
        ok $r->installed_like(qr/^Try-Tiny-0\.30$/); # ported: was a cpm log match
        note $r->err;
        my $file = path($r->local, "lib/perl5/App/ChangeShebang.pm");
        my $content = $file->slurp_raw;
        my $want = q{our $VERSION = '0.05';};
        like $content, qr{\Q$want};

        # 2nd time; only install git
        $r = cpm_install "--cpmfile", "$cpmfile";
        is $r->exit, 0;
        ok $r->installed_like(qr/^App-ChangeShebang-/); # ported: was a cpm log match
        unlike $r->err, qr/CPAN-Mirror-Tiny/;
        unlike $r->err, qr/HTTP-Tinyish/;
        unlike $r->err, qr/Try-Tiny/;
    };
};

subtest dist_url => sub () {
    my $cpmfile = Path::Tiny->tempfile;
    $cpmfile->spew(<<'___');
prereqs:
    runtime:
        requires:
            Path::Class: { version: '0.26', dist: "KWILLIAMS/Path-Class-0.26.tar.gz" }
            Hash::MultiValue: { dist: "MIYAGAWA/Hash-MultiValue-0.15.tar.gz" }
            Cookie::Baker: { dist: "KAZEBURO/Cookie-Baker-0.08.tar.gz", mirror: "http://www.cpan.org/" }
            Try::Tiny: { version: '0.28', url: "http://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz" }
___

    with_same_local {
        my $r = cpm_install "--cpmfile", "$cpmfile";
        is $r->exit, 0;

        ok $r->installed_like(qr/^Hash-MultiValue-0\.15$/); # ported: was a cpm log match
        ok $r->installed_like(qr/^Path-Class-0\.26$/); # ported: was a cpm log match
        ok $r->installed_like(qr/^Cookie-Baker-0\.08$/); # ported: was a cpm log match
        like $r->log, qr!Fetching \Qhttp://www.cpan.org/authors/id/K/KA/KAZEBURO/Cookie-Baker-0.08.tar.gz\E!;
        ok $r->installed_like(qr/^Try-Tiny-0\.28$/); # ported: was a cpm log match
        like $r->log, qr!Fetching \Qhttp://backpan.perl.org/authors/id/E/ET/ETHER/Try-Tiny-0.28.tar.gz\E!;

        $r = cpm_install "--cpmfile", "$cpmfile";
        is $r->exit, 0;
        is_deeply [$r->installed], [], 'nothing to install'; # ported: was 'All requirements are satisfied'
    };
};

# added for bead: with no targets and no --cpmfile/--cpanfile, ./cpm.yml comes before
# ./cpanfile (App::cpm::CLI's locate_dependency_file), and cpanfile.snapshot still pins
subtest default_file => sub () {
    my $guard = tempd;
    path("cpm.yml")->spew(<<'___');
prereqs:
    runtime:
        requires:
            File::pushd:
features:
    hoge:
        description: common::sense
        prereqs:
            runtime:
                requires:
                    common::sense: { version: '== 3.75' }
___
    path("cpanfile")->spew("requires 'Try::Tiny';\n");
    path("cpanfile.snapshot")->spew(<<'___');
# carton snapshot format: version 1.0
DISTRIBUTIONS
  File-pushd-1.014
    pathname: D/DA/DAGOLDEN/File-pushd-1.014.tar.gz
    provides:
      File::pushd 1.014
    requirements:
      ExtUtils::MakeMaker 0
___

    my $r = cpm_install;
    is $r->exit, 0 or diag $r->err;
    ok $r->installed_like(qr/^File-pushd-1\.014$/), "the snapshot's version";
    ok !$r->installed_like(qr/^Try-Tiny-/), "cpanfile isn't read";
    ok !$r->installed_like(qr/^common-sense-/);

    $r = cpm_install "--feature", "hoge";
    is $r->exit, 0 or diag $r->err;
    ok $r->installed_like(qr/^common-sense-3\.75$/);

    $r = cpm_install "--cpanfile", "cpanfile";
    is $r->exit, 0 or diag $r->err;
    ok $r->installed_like(qr/^Try-Tiny-/), "--cpanfile picks the cpanfile";
};

done_testing;
