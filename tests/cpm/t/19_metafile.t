use v5.24;
use warnings;
use experimental qw(lexical_subs signatures);
use Test::More;

use Bead::Test::Cpm;
use Path::Tiny;
use File::pushd 'tempd';

subtest basic => sub () {
    my $metafile = Path::Tiny->tempfile;
    $metafile->spew(<<'EOF');
{
  "name": "_",
  "version": "1",
  "dynamic_config": 0,
  "meta-spec": {
    "version": 2
  },
  "x_static_install": 1,
  "prereqs": {
    "runtime": {
      "requires": {
        "File::pushd": "0"
      }
    }
  },
  "optional_features": {
    "hoge": {
      "prereqs": {
        "runtime": {
          "requires": {
            "common::sense": "0"
          }
        }
      }
    }
  }
}
EOF
    my $r = cpm_install "--metafile", $metafile;
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    unlike $r->err, qr/common-sense/;

    $r = cpm_install "--feature", "hoge", "--metafile", $metafile;
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
    ok $r->installed_like(qr/^common-sense-[^\|]+$/); # ported: was a cpm log match
};

subtest dynamic_config => sub () {
    my $guard = tempd;
    Path::Tiny->new('META.json')->spew(<<'EOF');
{
  "name": "_",
  "version": "1",
  "dynamic_config": 1,
  "meta-spec": {
    "version": 2
  },
  "prereqs": {
    "runtime": {
      "requires": {
        "File::pushd": "0"
      }
    }
  }
}
EOF
    my $r = cpm_install;
    isnt $r->exit, 0;
    unlike $r->err, qr/DONE install File-pushd-/;

    Path::Tiny->new('META.json')->spew(<<'EOF');
{
  "name": "_",
  "version": "1",
  "dynamic_config": 0,
  "meta-spec": {
    "version": 2
  },
  "prereqs": {
    "runtime": {
      "requires": {
        "File::pushd": "0"
      }
    }
  }
}
EOF
    $r = cpm_install;
    is $r->exit, 0;
    ok $r->installed_like(qr/^File-pushd-[^\|]+$/); # ported: was a cpm log match
};

done_testing;
